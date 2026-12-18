//! 自动切片：按静音切出「有内容」的段落，去掉冷场。
//! 后续想上更聪明的（弹幕热度、ASR 关键词、LLM 打分），在 candidates() 这一层接就行。

use crate::log_line;
use anyhow::{anyhow, Context, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Opts {
    pub ffmpeg: PathBuf,
    pub out_dir: PathBuf,
    pub noise_db: f32,
    pub min_silence: f64,
    pub min_clip: f64,
    pub pad: f64,
    pub limit: usize,
}

struct Gap {
    start: f64,
    end: f64,
}

pub fn run(file: &str, o: &Opts) -> Result<()> {
    let src = Path::new(file);
    if !src.is_file() {
        return Err(anyhow!("找不到文件：{file}"));
    }
    std::fs::create_dir_all(&o.out_dir)?;

    let total = probe_duration(&o.ffmpeg, src).unwrap_or(0.0);
    log_line(&format!(
        "时长 {:.1} 秒，阈值 {}dB / 静音 ≥{:.0}s",
        total, o.noise_db, o.min_silence
    ));

    let gaps = detect_silence(&o.ffmpeg, src, o.noise_db, o.min_silence)?;
    log_line(&format!("检测到 {} 段静音", gaps.len()));

    let keep = candidates(&gaps, total, o.min_clip);
    if keep.is_empty() {
        log_line("没有值得保留的片段（全片都在说话，或全片都安静）");
        return Ok(());
    }

    log_line(&format!("候选片段 {} 段，开始剪切", keep.len()));
    let stem = src.file_stem().and_then(|s| s.to_str()).unwrap_or("clip");
    let mut made = Vec::new();

    for (i, (s, e)) in keep.iter().take(o.limit).enumerate() {
        let a = (s - o.pad).max(0.0);
        let dur = ((e + o.pad) - a).max(0.5);
        let out = o.out_dir.join(format!("{stem}_{:02}.mp4", i + 1));
        log_line(&format!(
            "[{:02}] {:.1}s → {:.1}s（{:.0}s）",
            i + 1,
            a,
            a + dur,
            dur
        ));
        let st = Command::new(&o.ffmpeg)
            .arg("-hide_banner")
            .args(["-loglevel", "error"])
            .arg("-ss")
            .arg(format!("{a:.3}"))
            .arg("-i")
            .arg(src)
            .arg("-t")
            .arg(format!("{dur:.3}"))
            .args(["-c", "copy"])
            .args(["-avoid_negative_ts", "make_zero"])
            .arg("-y")
            .arg(&out)
            .status()
            .context("切片段时起不来 ffmpeg")?;
        if !st.success() {
            log_line(&format!("  第 {} 段切失败：{st}", i + 1));
            continue;
        }
        made.push(out);
    }

    log_line(&format!("完成，{} 个片段在 {}", made.len(), o.out_dir.display()));
    Ok(())
}

/// 静音区间取反 = 有内容的区间，太短的扔掉，间隔太近的合并
fn candidates(gaps: &[Gap], total: f64, min_len: f64) -> Vec<(f64, f64)> {
    let end = if total > 0.0 { total } else { f64::MAX };
    let mut keep: Vec<(f64, f64)> = Vec::new();
    let mut cursor = 0.0;

    for g in gaps {
        if g.start > cursor + 0.2 {
            keep.push((cursor, g.start));
        }
        cursor = g.end.max(cursor);
    }
    if end > cursor + 0.2 {
        keep.push((cursor, end));
    }

    // 合并间隔小于 1.5 秒的相邻段（一句话中间换气不算断）
    let mut merged: Vec<(f64, f64)> = Vec::new();
    for (s, e) in keep {
        if let Some(last) = merged.last_mut() {
            if s - last.1 < 1.5 {
                last.1 = e;
                continue;
            }
        }
        merged.push((s, e));
    }
    merged.into_iter().filter(|(s, e)| e - s >= min_len).collect()
}

fn detect_silence(ffmpeg: &Path, file: &Path, noise: f32, min_sil: f64) -> Result<Vec<Gap>> {
    let out = Command::new(ffmpeg)
        .arg("-hide_banner")
        .arg("-nostats")
        .arg("-i")
        .arg(file)
        .arg("-af")
        .arg(format!("silencedetect=noise={noise}dB:d={min_sil}"))
        .args(["-f", "null"])
        .arg("-")
        .output()
        .context("跑 silencedetect 失败")?;

    let text = String::from_utf8_lossy(&out.stderr);
    let mut gaps = Vec::new();
    let mut open: Option<f64> = None;
    for line in text.lines() {
        if let Some(i) = line.find("silence_start:") {
            open = line[i + 14..]
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok());
        } else if let Some(i) = line.find("silence_end:") {
            let e = line[i + 12..]
                .split_whitespace()
                .next()
                .and_then(|v| v.parse::<f64>().ok());
            if let (Some(s), Some(e)) = (open.take(), e) {
                gaps.push(Gap { start: s, end: e });
            }
        }
    }
    // 结尾还在静音里：补一个到结尾的开放段，靠 candidates 的 total 收口
    if let Some(s) = open {
        gaps.push(Gap {
            start: s,
            end: f64::MAX,
        });
    }
    Ok(gaps)
}

/// 有 ffprobe 就用它，没有就从 `ffmpeg -i` 的日志里抠 Duration
fn probe_duration(ffmpeg: &Path, file: &Path) -> Option<f64> {
    let probe = ffmpeg.with_file_name(if cfg!(windows) { "ffprobe.exe" } else { "ffprobe" });
    if probe.is_file() {
        if let Ok(out) = Command::new(probe)
            .args(["-v", "error", "-show_entries", "format=duration"])
            .args(["-of", "default=nw=1:nk=1"])
            .arg(file)
            .output()
        {
            if let Ok(d) = String::from_utf8_lossy(&out.stdout).trim().parse::<f64>() {
                return Some(d);
            }
        }
    }

    let out = Command::new(ffmpeg)
        .arg("-hide_banner")
        .arg("-i")
        .arg(file)
        .output()
        .ok()?;
    let text = String::from_utf8_lossy(&out.stderr);
    let i = text.find("Duration: ")?;
    let stamp = text[i + 10..].split(',').next()?.trim();
    let mut it = stamp.split(':');
    let h: f64 = it.next()?.parse().ok()?;
    let m: f64 = it.next()?.parse().ok()?;
    let s: f64 = it.next()?.parse().ok()?;
    Some(h * 3600.0 + m * 60.0 + s)
}
