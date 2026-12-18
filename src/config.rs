//! 自己的配置文件：slrec.json，跟 exe 放一起。
//! 命令行优先级最高，其次环境变量，最后才看这里。

use anyhow::{anyhow, Result};
use serde_json::{json, Value};
use std::path::{Path, PathBuf};

pub struct Config {
    pub sessdata: String,
    pub out_dir: String,
    pub qn: u32,
    pub min_qn: u64,
    pub segment: u64,
    pub format: String,
    pub ffmpeg: String,
    pub noise: f32,
    pub min_silence: f64,
    pub min_clip: f64,
    pub pad: f64,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            sessdata: String::new(),
            out_dir: "recordings".into(),
            qn: 400,
            min_qn: 400,
            segment: 1800,
            format: "flv".into(),
            ffmpeg: String::new(),
            noise: -35.0,
            min_silence: 2.0,
            min_clip: 20.0,
            pad: 1.0,
        }
    }
}

/// 默认位置：exe 同目录的 slrec.json
pub fn default_path() -> PathBuf {
    std::env::current_exe()
        .ok()
        .and_then(|p| p.parent().map(|d| d.join("slrec.json")))
        .unwrap_or_else(|| PathBuf::from("slrec.json"))
}

impl Config {
    pub fn load(p: &Path) -> Self {
        let mut c = Config::default();
        let Ok(txt) = std::fs::read_to_string(p) else {
            return c;
        };
        let Ok(v) = serde_json::from_str::<Value>(&txt) else {
            eprintln!("[slrec] 配置文件不是合法 JSON，按默认值走：{}", p.display());
            return c;
        };
        let s = |k: &str| v.get(k).and_then(|x| x.as_str()).map(str::to_string);
        if let Some(x) = s("sessdata") {
            c.sessdata = x.trim().to_string();
        }
        if let Some(x) = s("out_dir").filter(|x| !x.trim().is_empty()) {
            c.out_dir = x;
        }
        if let Some(x) = v.get("qn").and_then(|x| x.as_u64()) {
            c.qn = x as u32;
        }
        if let Some(x) = v.get("min_qn").and_then(|x| x.as_u64()) {
            c.min_qn = x;
        }
        if let Some(x) = v.get("segment").and_then(|x| x.as_u64()) {
            if x > 0 {
                c.segment = x;
            }
        }
        if let Some(x) = s("format").filter(|x| x == "flv" || x == "ts") {
            c.format = x;
        }
        if let Some(x) = s("ffmpeg") {
            c.ffmpeg = x;
        }
        if let Some(x) = v.get("noise").and_then(|x| x.as_f64()) {
            c.noise = x as f32;
        }
        if let Some(x) = v.get("min_silence").and_then(|x| x.as_f64()) {
            c.min_silence = x;
        }
        if let Some(x) = v.get("min_clip").and_then(|x| x.as_f64()) {
            c.min_clip = x;
        }
        if let Some(x) = v.get("pad").and_then(|x| x.as_f64()) {
            c.pad = x;
        }
        c
    }

    pub fn save(&self, p: &Path) -> Result<()> {
        let v = json!({
            "sessdata": self.sessdata,
            "out_dir": self.out_dir,
            "qn": self.qn,
            "min_qn": self.min_qn,
            "segment": self.segment,
            "format": self.format,
            "ffmpeg": self.ffmpeg,
            "noise": self.noise,
            "min_silence": self.min_silence,
            "min_clip": self.min_clip,
            "pad": self.pad,
        });
        if let Some(dir) = p.parent() {
            std::fs::create_dir_all(dir).ok();
        }
        std::fs::write(p, serde_json::to_string_pretty(&v)? + "\n")
            .map_err(|e| anyhow!("写不进 {}：{e}", p.display()))
    }
}

/// 尽量从粘进来的东西里抠出 SESSDATA：整条 Cookie、带引号、只带值都行
pub fn extract_sessdata(raw: &str) -> String {
    let t = raw.trim().trim_matches('"').trim();
    if let Some(i) = t.find("SESSDATA=") {
        let rest = &t[i + 9..];
        let end = rest
            .find(|c| c == ';' || c == '\n' || c == '\r' || c == ' ' || c == '\t')
            .unwrap_or(rest.len());
        return rest[..end].trim().to_string();
    }
    t.to_string()
}

/// Windows 剪贴板里的文本（浏览器复制完直接跑 slrec login 就行）
#[cfg(windows)]
pub fn read_clipboard() -> Option<String> {
    use std::ffi::c_void;
    #[link(name = "user32")]
    extern "system" {
        fn OpenClipboard(h: *mut c_void) -> i32;
        fn CloseClipboard() -> i32;
        fn IsClipboardFormatAvailable(f: u32) -> i32;
        fn GetClipboardData(f: u32) -> *mut c_void;
    }
    extern "system" {
        fn GlobalLock(h: *mut c_void) -> *mut c_void;
        fn GlobalUnlock(h: *mut c_void) -> i32;
    }
    const CF_UNICODETEXT: u32 = 13;
    unsafe {
        if IsClipboardFormatAvailable(CF_UNICODETEXT) == 0 {
            return None;
        }
        if OpenClipboard(std::ptr::null_mut()) == 0 {
            return None;
        }
        let h = GetClipboardData(CF_UNICODETEXT);
        if h.is_null() {
            CloseClipboard();
            return None;
        }
        let p = GlobalLock(h) as *mut u16;
        if p.is_null() {
            CloseClipboard();
            return None;
        }
        let mut len = 0usize;
        while *p.add(len) != 0 && len < 1_000_000 {
            len += 1;
        }
        let s = String::from_utf16_lossy(std::slice::from_raw_parts(p, len));
        GlobalUnlock(h);
        CloseClipboard();
        Some(s)
    }
}

#[cfg(not(windows))]
pub fn read_clipboard() -> Option<String> {
    None
}

pub fn read_stdin_line() -> Option<String> {
    use std::io::Write;
    print!("把 SESSDATA 粘进来后回车：");
    std::io::stdout().flush().ok();
    let mut s = String::new();
    if std::io::stdin().read_line(&mut s).is_err() {
        return None;
    }
    let s = s.trim().to_string();
    if s.is_empty() {
        None
    } else {
        Some(s)
    }
}

/// 打码：只露头尾，够核对身份又不至于被截图带走
pub fn mask(s: &str) -> String {
    let n = s.chars().count();
    if n == 0 {
        return "（空）".into();
    }
    if n <= 12 {
        return "*".repeat(n);
    }
    let head: String = s.chars().take(10).collect();
    let tail: String = s.chars().skip(n - 4).collect();
    format!("{head}…{tail}（{n} 字符）")
}
