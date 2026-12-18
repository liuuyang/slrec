//! 录制主循环：解析 -> 起 ffmpeg -> 断了就重来，直到时长到了或被 Ctrl+C。

use crate::bili::{self, Kind};
use crate::log_line;
use anyhow::{anyhow, Result};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

pub struct Opts {
    pub out: PathBuf,
    pub segment: u64,
    pub ffmpeg: PathBuf,
    pub qn: u32,
    pub wait: bool,
    pub duration: Option<u64>,
    pub container: String,
    /// 能接受的最低画质码，低于它就报错（默认 400 = 蓝光 1080P）
    pub min_qn: u64,
    pub allow_lower: bool,
}

pub fn run(target: &str, o: &Opts) -> Result<()> {
    std::fs::create_dir_all(&o.out)?;
    let start = Instant::now();

    // 直接给流地址：当成一条固定 URL 录
    if target.starts_with("http") && bili::parse_room(target).is_none() {
        log_line(&format!("固定流地址，开始录制：{target}"));
        let url = target.to_string();
        let kind = if url.contains(".m3u8") { Kind::Hls } else { Kind::Flv };
        return loop_record(|| Ok((url.clone(), kind)), o, start);
    }

    let room = bili::parse_room(target)
        .ok_or_else(|| anyhow!("认不出这个地址：{target}（要 B 站直播间地址/房间号，或 http(s) 流地址）"))?;

    log_line(&format!("直播间 {room}，目标目录 {}", o.out.display()));

    let mut announced = false;

    loop {
        if let Some(d) = o.duration {
            if start.elapsed() >= Duration::from_secs(d) {
                log_line("到达设定时长，收工");
                return Ok(());
            }
        }

        let (info, stream) = match bili::resolve(room, o.qn) {
            Ok(v) => v,
            Err(e) => {
                log_line(&format!("解析失败（{e}），10 秒后重试"));
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
        };

        if !announced && (!info.title.is_empty() || !info.anchor.is_empty()) {
            log_line(&format!("[{}] {} · {}", info.room_id, info.anchor, info.title));
            announced = true;
        }

        let Some(st) = stream else {
            if info.live {
                log_line("接口说在播，但没给流地址，10 秒后再试");
                std::thread::sleep(Duration::from_secs(10));
                continue;
            }
            if !o.wait {
                return Err(anyhow!("直播间未开播（加 --wait 可以蹲守）"));
            }
            log_line("未开播，20 秒后再看");
            std::thread::sleep(Duration::from_secs(20));
            continue;
        };

        let url = st.url.clone();
        let kind = st.kind;

        // 画质门槛：宁可停下来说清楚，也不偷偷录成 720P
        if st.qn < o.min_qn && !o.allow_lower {
            return Err(anyhow!(
                "服务端只给到 {}（qn={}），低于要求的 {}（qn={}）。\n\
                 先确认 cookie 生效：slrec check --cookie <SESSDATA>（看 isLogin 是否 true）；\n\
                 确实只能拿到这个画质、又愿意接受时，加 --allow-lower。",
                bili::qn_name(st.qn),
                st.qn,
                bili::qn_name(o.min_qn),
                o.min_qn
            ));
        }

        log_line(&format!(
            "开录（{} · {}）：{}",
            if kind == Kind::Flv { "flv" } else { "hls" },
            bili::qn_name(st.qn),
            short_url(&url)
        ));
        rec_once(&url, kind, o, remaining(o, start))?;
        // -t 到点 ffmpeg 会正常退出，这时候别再重连一次去多录一小段碎片
        if let Some(d) = o.duration {
            if start.elapsed() >= Duration::from_secs(d) {
                log_line("到达设定时长，收工");
                return Ok(());
            }
        }
        log_line("这一路流结束，3 秒后重新解析");
        std::thread::sleep(Duration::from_secs(3));
    }
}

/// 还剩多少秒要录；没设 --duration 就是 None
fn remaining(o: &Opts, start: Instant) -> Option<f64> {
    o.duration.map(|d| {
        let done = start.elapsed().as_secs_f64();
        (d as f64 - done).max(1.0)
    })
}

fn loop_record<F>(mut next: F, o: &Opts, start: Instant) -> Result<()>
where
    F: FnMut() -> Result<(String, Kind)>,
{
    loop {
        let (url, kind) = next()?;
        let left = remaining(o, start);
        rec_once(&url, kind, o, left)?;
        if left.is_some() {
            log_line("到达设定时长，收工");
            return Ok(());
        }
        log_line("流结束，5 秒后重连");
        std::thread::sleep(Duration::from_secs(5));
    }
}

fn rec_once(url: &str, kind: Kind, o: &Opts, limit: Option<f64>) -> Result<()> {
    let pattern = o.out.join(format!("rec_%Y%m%d_%H%M%S.{}", o.container));
    let pattern_s = pattern.to_string_lossy().to_string();

    let mut cmd = Command::new(&o.ffmpeg);
    cmd.arg("-hide_banner")
        .args(["-loglevel", "warning"])
        .args(["-rw_timeout", "15000000"])
        .args(["-user_agent", bili::UA]);
    let mut headers = String::from("Referer: https://live.bilibili.com/\r\n");
    // cookie 只发给 B 站的域名，别泄露给第三方 CDN
    if url.contains("bilibili") || url.contains("bilivideo") {
        if let Some(c) = bili::cookie_header() {
            headers.push_str(&format!("Cookie: {c}\r\n"));
        }
    }
    cmd.args(["-headers", &headers]);
    if kind == Kind::Flv {
        cmd.args(["-reconnect", "1"])
            .args(["-reconnect_streamed", "1"])
            .args(["-reconnect_delay_max", "5"]);
    }
    cmd.args(["-i", url]);
    if let Some(t) = limit {
        cmd.args(["-t", &format!("{t:.0}")]);
    }
    cmd.args(["-map", "0"])
        .args(["-c", "copy"])
        .args(["-f", "segment"])
        .args(["-segment_time", &o.segment.to_string()])
        .args(["-reset_timestamps", "1"])
        .args(["-strftime", "1"])
        .arg(&pattern_s)
        .stdin(Stdio::null());

    let status = cmd.status().map_err(|e| anyhow!("起不来 ffmpeg（{}）：{e}", o.ffmpeg.display()))?;
    log_line(&format!("ffmpeg 退出：{status}"));
    Ok(())
}

pub fn find_ffmpeg(preferred: &str) -> PathBuf {
    let p = Path::new(preferred);
    if !preferred.is_empty() {
        if p.is_file() {
            return p.to_path_buf();
        }
        let exe = p.join("ffmpeg.exe");
        if exe.is_file() {
            return exe;
        }
        let bin = p.join("bin").join("ffmpeg.exe");
        if bin.is_file() {
            return bin;
        }
    }
    for c in ["D:\\dev\\ffmpeg\\ffmpeg.exe", "D:\\dev\\ffmpeg\\bin\\ffmpeg.exe"] {
        if Path::new(c).is_file() {
            return PathBuf::from(c);
        }
    }
    PathBuf::from("ffmpeg")
}

fn short_url(u: &str) -> String {
    match u.find('?') {
        Some(i) if u.len() > 90 => format!("{}…（{} 字符）", &u[..i], u.len()),
        _ => u.to_string(),
    }
}
