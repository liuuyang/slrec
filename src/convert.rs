//! 批量转 MP4：把一个目录里录完的 flv / ts 一把梭成 mp4。
//! -c copy 是无损的（几秒钟一个），x264/x265/nvenc 才是重编码。

use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::process::Command;

pub struct Opts {
    pub ffmpeg: PathBuf,
    pub out: Option<PathBuf>,
    pub codec: String,
    pub crf: u32,
    pub preset: String,
    pub fps: Option<u32>,
    pub delete: bool,
    pub force: bool,
    pub recursive: bool,
}

pub fn run(dir: &Path, o: &Opts) -> Result<()> {
    if !dir.is_dir() {
        return Err(anyhow!("不是目录：{}", dir.display()));
    }
    let mut files = Vec::new();
    walk(dir, o.recursive, &mut files)?;
    files.sort();
    if files.is_empty() {
        println!("{} 下没有 flv / ts 文件", dir.display());
        return Ok(());
    }

    println!(
        "共 {} 个文件，编码 {}，输出到 {}",
        files.len(),
        o.codec,
        o.out
            .as_ref()
            .map(|p| p.display().to_string())
            .unwrap_or_else(|| "各自源目录".into())
    );

    let mut ok = 0;
    let mut skip = 0;
    let mut fail = 0;
    let mut in_bytes = 0u64;
    let mut out_bytes = 0u64;

    for (i, src) in files.iter().enumerate() {
        let tag = format!("[{}/{}]", i + 1, files.len());
        let dst = target_of(src, o);
        if dst.exists() && !o.force {
            println!("{tag} 跳过（已存在）{}", dst.file_name().unwrap_or_default().to_string_lossy());
            skip += 1;
            continue;
        }
        if let Some(d) = dst.parent() {
            std::fs::create_dir_all(d).ok();
        }
        println!("{tag} {} → {}", src.file_name().unwrap_or_default().to_string_lossy(), dst.file_name().unwrap_or_default().to_string_lossy());
        match convert_one(&o.ffmpeg, src, &dst, o) {
            Ok(()) => {
                let si = std::fs::metadata(src).map(|m| m.len()).unwrap_or(0);
                let so = std::fs::metadata(&dst).map(|m| m.len()).unwrap_or(0);
                in_bytes += si;
                out_bytes += so;
                println!(
                    "     {} → {}",
                    human(si),
                    human(so)
                );
                if o.delete {
                    if let Err(e) = std::fs::remove_file(src) {
                        println!("     源文件删不掉：{e}");
                    }
                }
                ok += 1;
            }
            Err(e) => {
                println!("     失败：{e}");
                fail += 1;
            }
        }
    }

    println!(
        "\n完成：成功 {ok}，跳过 {skip}，失败 {fail}；{} → {}",
        human(in_bytes),
        human(out_bytes)
    );
    if fail > 0 {
        return Err(anyhow!("{fail} 个文件没转成功"));
    }
    Ok(())
}

fn target_of(src: &Path, o: &Opts) -> PathBuf {
    let dir = o
        .out
        .clone()
        .unwrap_or_else(|| src.parent().unwrap_or_else(|| Path::new(".")).to_path_buf());
    let stem = src.file_stem().unwrap_or_default().to_string_lossy().to_string();
    dir.join(format!("{stem}.mp4"))
}

fn convert_one(ffmpeg: &Path, src: &Path, dst: &Path, o: &Opts) -> Result<()> {
    let mut cmd = Command::new(ffmpeg);
    cmd.arg("-hide_banner").arg("-loglevel").arg("warning").arg("-y");
    cmd.arg("-i").arg(src);

    let crf = o.crf.to_string();
    let preset = o.preset.clone();
    match o.codec.as_str() {
        "copy" => {
            cmd.args(["-c", "copy"]);
        }
        "x264" => {
            cmd.args(["-c:v", "libx264", "-crf", &crf, "-preset", &preset]);
            cmd.args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k"]);
        }
        "x265" => {
            cmd.args(["-c:v", "libx265", "-crf", &crf, "-preset", &preset]);
            cmd.args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k"]);
            cmd.args(["-tag:v", "hvc1"]);
        }
        "nvenc" => {
            cmd.args(["-c:v", "h264_nvenc", "-rc", "vbr", "-cq", &crf, "-preset", &preset]);
            cmd.args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k"]);
        }
        "nvenc-hevc" => {
            cmd.args(["-c:v", "hevc_nvenc", "-rc", "vbr", "-cq", &crf, "-preset", &preset]);
            cmd.args(["-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "128k"]);
            cmd.args(["-tag:v", "hvc1"]);
        }
        other => return Err(anyhow!("不认识的编码：{other}")),
    }
    // 改帧率只能重编码，copy 时忽略
    if let Some(f) = o.fps {
        if o.codec != "copy" {
            cmd.args(["-r", &f.to_string()]);
        }
    }
    cmd.arg("-movflags").arg("+faststart");
    cmd.arg(dst);

    let out = cmd.output().map_err(|e| anyhow!("起不来 ffmpeg：{e}"))?;
    if !out.status.success() {
        let msg = String::from_utf8_lossy(&out.stderr);
        let tail: Vec<&str> = msg.lines().rev().take(3).collect();
        return Err(anyhow!("ffmpeg 退出 {}：{}", out.status, tail.into_iter().rev().collect::<Vec<_>>().join(" | ")));
    }
    if !dst.exists() {
        return Err(anyhow!("ffmpeg 说成功但没产物"));
    }
    Ok(())
}

fn walk(dir: &Path, recursive: bool, out: &mut Vec<PathBuf>) -> Result<()> {
    for e in std::fs::read_dir(dir)? {
        let p = e?.path();
        if p.is_dir() {
            if recursive {
                walk(&p, recursive, out)?;
            }
            continue;
        }
        if let Some(ext) = p.extension().and_then(|s| s.to_str()) {
            if ext.eq_ignore_ascii_case("flv") || ext.eq_ignore_ascii_case("ts") {
                out.push(p);
            }
        }
    }
    Ok(())
}

fn human(n: u64) -> String {
    const U: [&str; 4] = ["B", "KB", "MB", "GB"];
    let mut v = n as f64;
    let mut i = 0;
    while v >= 1024.0 && i < U.len() - 1 {
        v /= 1024.0;
        i += 1;
    }
    format!("{v:.1} {}", U[i])
}
