//! slrec —— 直播录制 + 静音切片。
//! 用法：
//!   slrec record live.bilibili.com/12345 --wait
//!   slrec record https://.../live.m3u8 --out D:\rec
//!   slrec clip D:\rec\rec_20260101_120000.flv

mod bili;
mod clip;
mod config;
mod convert;
mod record;

use anyhow::{anyhow, Result};
use config::Config;
use std::path::{Path, PathBuf};
use std::time::{SystemTime, UNIX_EPOCH};

fn main() {
    #[cfg(windows)]
    utf8_console();

    if let Err(e) = real_main() {
        eprintln!("[slrec] 出错：{e:#}");
        std::process::exit(1);
    }
}

fn real_main() -> Result<()> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let Some(cmd) = args.first().cloned() else {
        usage();
        return Ok(());
    };

    let cfg_path = pick_config_path(&args[1..]);
    let mut cfg = Config::load(&cfg_path);

    match cmd.as_str() {
        "-h" | "--help" | "help" => {
            usage();
            Ok(())
        }
        // 把 cookie 存进自己的配置：优先用 --value，其次剪贴板，最后手动粘
        "login" => {
            let a = Args::parse(&args[1..], &cfg)?;
            let raw = if let Some(v) = a.cookie.clone().filter(|v| !v.trim().is_empty()) {
                v
            } else if let Some(c) = config::read_clipboard() {
                let got = config::extract_sessdata(&c);
                if got.len() > 20 {
                    println!("从剪贴板取到 SESSDATA（{} 字符）", got.chars().count());
                    got
                } else {
                    config::read_stdin_line()
                        .map(|s| config::extract_sessdata(&s))
                        .ok_or_else(|| anyhow!("剪贴板里不像 SESSDATA，手动粘也没给"))?
                }
            } else {
                config::read_stdin_line()
                    .map(|s| config::extract_sessdata(&s))
                    .ok_or_else(|| anyhow!("没读到内容"))?
            };
            if raw.is_empty() {
                return Err(anyhow!("SESSDATA 是空的"));
            }
            cfg.sessdata = raw;
            cfg.save(&cfg_path)?;
            println!("已写入 {}", cfg_path.display());
            check_login(&cfg.sessdata, &cfg_path.display().to_string())
        }
        // 看当前配置在哪、长什么样
        "config" => {
            if args.get(1).map(|s| s.as_str()) == Some("init") {
                cfg.save(&cfg_path)?;
                println!("已写入默认配置 {}", cfg_path.display());
                return Ok(());
            }
            println!("配置文件：{}", cfg_path.display());
            println!(
                "  sessdata    = {}",
                config::mask(&cfg.sessdata)
            );
            println!("  out_dir     = {}", cfg.out_dir);
            println!(
                "  qn          = {}（{}）",
                cfg.qn,
                bili::qn_name(cfg.qn as u64)
            );
            println!(
                "  min_qn      = {}（{}）",
                cfg.min_qn,
                bili::qn_name(cfg.min_qn)
            );
            println!("  segment     = {} 秒", cfg.segment);
            println!("  format      = {}", cfg.format);
            println!(
                "  ffmpeg      = {}",
                if cfg.ffmpeg.is_empty() {
                    "（自动找）".to_string()
                } else {
                    cfg.ffmpeg.clone()
                }
            );
            println!("  noise/pad   = {} dB / {} 秒", cfg.noise, cfg.pad);
            Ok(())
        }
        "record" | "rec" | "r" => {
            let target = args
                .get(1)
                .ok_or_else(|| anyhow!("record 后面要跟直播间地址 / 房间号 / 流地址"))?
                .clone();
            let a = Args::parse(&args[2..], &cfg)?;
            a.apply_cookie(&cfg, &cfg_path);
            if a.probe {
                return probe(&target, a.qn);
            }
            let o = record::Opts {
                out: a.out.unwrap_or_else(|| PathBuf::from(&cfg.out_dir)),
                segment: a.segment,
                ffmpeg: record::find_ffmpeg(&a.ffmpeg),
                qn: a.qn,
                wait: a.wait,
                duration: a.duration,
                container: a.container,
                min_qn: a.min_qn,
                allow_lower: a.allow_lower,
            };
            log_line(&format!("ffmpeg：{}", o.ffmpeg.display()));
            log_line(&format!("配置文件：{}", cfg_path.display()));
            record::run(&target, &o)
        }
        "check" => {
            let a = Args::parse(&args[1..], &cfg)?;
            let (ck, from) = resolve_cookie(&a, &cfg, &cfg_path);
            if ck.is_empty() {
                println!("没有 cookie：跑一次 slrec login 存进来（剪贴板直接能用）");
                println!("当前是未登录身份，B 站直播只会给到 250（超清 720P）");
                return Ok(());
            }
            println!("cookie 来源：{from}");
            check_login(&ck, &from)
        }
        "clip" | "c" => {
            let file = args
                .get(1)
                .ok_or_else(|| anyhow!("clip 后面要跟录制文件"))?
                .clone();
            let a = Args::parse(&args[2..], &cfg)?;
            let o = clip::Opts {
                ffmpeg: record::find_ffmpeg(&a.ffmpeg),
                out_dir: a.out.unwrap_or_else(|| PathBuf::from("clips")),
                noise_db: a.noise,
                min_silence: a.min_silence,
                min_clip: a.min_clip,
                pad: a.pad,
                limit: a.limit,
            };
            clip::run(&file, &o)
        }
        "convert" | "conv" | "mp4" => {
            let dir = args
                .get(1)
                .ok_or_else(|| anyhow!("convert 后面要跟目录，比如 slrec convert D:\\rec\\6"))?
                .clone();
            let a = Args::parse(&args[2..], &cfg)?;
            let o = convert::Opts {
                ffmpeg: record::find_ffmpeg(&a.ffmpeg),
                out: a.out,
                codec: a.codec,
                crf: a.crf,
                preset: a.preset,
                fps: a.fps,
                delete: a.delete,
                force: a.force,
                recursive: a.recursive,
            };
            convert::run(Path::new(&dir), &o)
        }
        // 老习惯：直接 slrec <地址> 也当 record
        other if other.starts_with('-') => {
            usage();
            Ok(())
        }
        other => {
            let a = Args::parse(&args[1..], &cfg)?;
            a.apply_cookie(&cfg, &cfg_path);
            let o = record::Opts {
                out: a.out.unwrap_or_else(|| PathBuf::from(&cfg.out_dir)),
                segment: a.segment,
                ffmpeg: record::find_ffmpeg(&a.ffmpeg),
                qn: a.qn,
                wait: a.wait,
                duration: a.duration,
                container: a.container,
                min_qn: a.min_qn,
                allow_lower: a.allow_lower,
            };
            record::run(other, &o)
        }
    }
}

/// 全局 --config：写在哪个子命令后面都认
fn pick_config_path(rest: &[String]) -> PathBuf {
    let mut i = 0;
    while i < rest.len() {
        if rest[i] == "--config" {
            if let Some(p) = rest.get(i + 1) {
                return PathBuf::from(p);
            }
        } else if let Some(v) = rest[i].strip_prefix("--config=") {
            return PathBuf::from(v);
        }
        i += 1;
    }
    config::default_path()
}

/// cookie 优先级：命令行 > 环境变量 > 配置文件
fn resolve_cookie(a: &Args, cfg: &Config, cfg_path: &Path) -> (String, String) {
    if let Some(c) = a.cookie.as_deref().map(str::trim).filter(|c| !c.is_empty()) {
        return (c.to_string(), "--cookie".into());
    }
    if let Ok(e) = std::env::var("SESSDATA") {
        let e = e.trim().to_string();
        if !e.is_empty() {
            return (e, "环境变量 SESSDATA".into());
        }
    }
    let s = cfg.sessdata.trim();
    if !s.is_empty() {
        return (s.to_string(), format!("配置文件 {}", cfg_path.display()));
    }
    (String::new(), String::new())
}

fn check_login(ck: &str, from: &str) -> Result<()> {
    let (ok, mid, uname, code) = bili::check_login(ck)?;
    println!("isLogin = {ok}   mid = {mid}   uname = {uname}   code = {code}");
    if ok {
        println!("cookie 生效（{from}）：直播接口会按登录身份下发画质");
    } else {
        println!("cookie 没生效（{from}）：过期或填错，浏览器重新复制一次，再跑 slrec login");
    }
    Ok(())
}

fn probe(target: &str, qn: u32) -> Result<()> {
    if target.starts_with("http") && bili::parse_room(target).is_none() {
        println!("直链：{target}");
        return Ok(());
    }
    let room = bili::parse_room(target)
        .ok_or_else(|| anyhow!("认不出这个地址：{target}"))?;
    let (info, st) = bili::resolve(room, qn)?;
    println!("房间 {} · {} · {}", info.room_id, info.anchor, info.title);
    println!("在播：{}", if info.live { "是" } else { "否" });
    match st {
        Some(s) => {
            println!("协议：{}", match s.kind {
                bili::Kind::Flv => "flv (http_stream)",
                bili::Kind::Hls => "hls (http_hls)",
            });
            println!("地址：{}", s.url);
        }
        None => println!("没有可用流（未开播，或接口没给）"),
    }
    Ok(())
}

struct Args {
    out: Option<PathBuf>,
    cookie: Option<String>,
    config: Option<PathBuf>,
    probe: bool,
    min_qn: u64,
    allow_lower: bool,
    segment: u64,
    ffmpeg: String,
    qn: u32,
    wait: bool,
    duration: Option<u64>,
    container: String,
    noise: f32,
    min_silence: f64,
    min_clip: f64,
    pad: f64,
    limit: usize,
    codec: String,
    crf: u32,
    preset: String,
    fps: Option<u32>,
    delete: bool,
    force: bool,
    recursive: bool,
}

impl Args {
    /// cookie 塞进环境变量，录制层内部统一从那里取
    fn apply_cookie(&self, cfg: &Config, cfg_path: &Path) {
        let (ck, _) = resolve_cookie(self, cfg, cfg_path);
        if !ck.is_empty() {
            std::env::set_var("SESSDATA", ck);
        }
    }

    fn parse(rest: &[String], base: &Config) -> Result<Self> {
        let mut a = Args {
            out: None,
            cookie: None,
            config: None,
            probe: false,
            min_qn: base.min_qn,
            allow_lower: false,
            segment: base.segment,
            ffmpeg: base.ffmpeg.clone(),
            qn: base.qn,
            wait: false,
            duration: None,
            container: base.format.clone(),
            noise: base.noise,
            min_silence: base.min_silence,
            min_clip: base.min_clip,
            pad: base.pad,
            limit: 50,
            codec: "copy".into(),
            crf: 23,
            preset: "medium".into(),
            fps: None,
            delete: false,
            force: false,
            recursive: false,
        };
        let mut i = 0;
        while i < rest.len() {
            let k = rest[i].as_str();
            let val = |i: &mut usize| -> Result<String> {
                *i += 1;
                rest.get(*i)
                    .cloned()
                    .ok_or_else(|| anyhow!("{k} 后面缺参数"))
            };
            match k {
                "-o" | "--out" => a.out = Some(PathBuf::from(val(&mut i)?)),
                "--segment" => a.segment = val(&mut i)?.parse()?,
                "--ffmpeg" => a.ffmpeg = val(&mut i)?,
                "--qn" => a.qn = val(&mut i)?.parse()?,
                "--cookie" => a.cookie = Some(val(&mut i)?),
                "--config" => a.config = Some(PathBuf::from(val(&mut i)?)),
                "--duration" => a.duration = Some(val(&mut i)?.parse()?),
                "--format" => a.container = val(&mut i)?,
                "--noise" => a.noise = val(&mut i)?.parse()?,
                "--min-silence" => a.min_silence = val(&mut i)?.parse()?,
                "--min-clip" => a.min_clip = val(&mut i)?.parse()?,
                "--pad" => a.pad = val(&mut i)?.parse()?,
                "--limit" => a.limit = val(&mut i)?.parse()?,
                "--wait" | "-w" => a.wait = true,
                "--probe" => a.probe = true,
                "--min-qn" => a.min_qn = val(&mut i)?.parse()?,
                "--allow-lower" => a.allow_lower = true,
                "--codec" => a.codec = val(&mut i)?,
                "--crf" => a.crf = val(&mut i)?.parse()?,
                "--preset" => a.preset = val(&mut i)?,
                "--fps" => a.fps = Some(val(&mut i)?.parse()?),
                "--delete" => a.delete = true,
                "--force" => a.force = true,
                "--recursive" => a.recursive = true,
                k if k.starts_with("--config=") => {
                    a.config = Some(PathBuf::from(&k[9..]));
                }
                "-h" | "--help" => {
                    usage();
                    std::process::exit(0);
                }
                other => return Err(anyhow!("不认识的参数：{other}")),
            }
            i += 1;
        }
        Ok(a)
    }
}

fn usage() {
    println!(
        r#"slrec —— 直播录制 + 自动切片

登录（SESSDATA 太长，别写命令行）:
  slrec login
    先把 SESSDATA 复制到剪贴板，然后直接跑这条：读剪贴板、存配置、当场验证
    也认整条 Cookie（会自己只挑 SESSDATA 那段）
    --value <SESSDATA>     不想用剪贴板就显式给

配置:
  slrec config              看配置文件在哪、当前值（cookie 打码）
  slrec config init         写一份默认配置
  --config <路径>           用别的配置文件，默认跟 exe 放一起的 slrec.json
  配置项：sessdata / out_dir / qn / min_qn / segment / format / ffmpeg
          noise / min_silence / min_clip / pad
  优先级：命令行 > 环境变量 SESSDATA > 配置文件

录制:
  slrec record <直播间地址|房间号|http(s)流> [选项]
    -o, --out <目录>       存哪，默认读配置里的 out_dir
    --segment <秒>         每段多长，默认 1800（半小时）
    --format <flv|ts>      分段容器，默认 flv
    --qn <画质码>          B 站画质，默认 400（蓝光 1080P，体积约原画一半）
                          --qn 10000 要原画，拿不到会自动降级
    --min-qn <画质码>      能接受的最低画质，默认 400（蓝光 1080P），低于它就报错退出
    --allow-lower          确实只能拿到低画质时，允许按低画质录
    --cookie <SESSDATA>    临时指定 cookie，不改配置文件
    --wait                 未开播就蹲守，开播自动开录
    --duration <秒>        录满多久收工
    --ffmpeg <路径>        ffmpeg 的 exe 或所在目录，默认自动找 D:\dev\ffmpeg

画质自检:
  slrec check
    打印 isLogin / mid / uname，确认配置里的 cookie 到底有没有生效

切片（按静音切掉冷场）:
  slrec clip <录制文件> [选项]
    -o, --out <目录>       输出目录，默认 clips
    --noise <-35>          静音阈值 dB
    --min-silence <2>      多长的静音算一段静音（秒）
    --min-clip <20>        短于这个的片段丢掉（秒）
    --pad <1>              每段前后各留多久（秒）
    --limit <50>           最多切几段

批量转 MP4:
  slrec convert <目录> [选项]
    --codec <copy|x264|x265|nvenc|nvenc-hevc>   默认 copy（无损，几秒一个）
    --crf <23>             转码质量，越小越清晰越大；x265 建议 26 左右
    --preset <medium>      编码速度：ultrafast … medium … veryslow
    --fps <30>             改帧率（重编码才生效）
    -o, --out <目录>       输出到别处，默认就在源目录
    --delete               转成功后删掉源 flv/ts
    --force                已有同名 mp4 也重转
    --recursive            连子目录一起

示例:
  slrec login                                  ← 复制完 SESSDATA 就跑这个
  slrec check
  slrec record live.bilibili.com/21452505 --wait
  slrec record 21452505 --duration 3600 --segment 600
  slrec convert D:\rec\21452505                ← 整目录转 mp4（无损）
  slrec convert D:\rec\21452505 --codec x265 --crf 26   ← 顺便压小
  slrec clip D:\rec\rec_20260118_201500.flv -o D:\rec\clips
"#
    );
}

pub fn log_line(msg: &str) {
    let ts = hhmmss();
    println!("[{ts}] {msg}");
    if let Ok(mut f) = std::fs::OpenOptions::new()
        .create(true)
        .append(true)
        .open("slrec.log")
    {
        use std::io::Write;
        let _ = writeln!(f, "[{ts}] {msg}");
    }
}

fn hhmmss() -> String {
    // Windows 直接问系统要本地时间，跟 ffmpeg 的 -strftime 文件名对得上；别的平台退回 UTC
    #[cfg(windows)]
    {
        #[repr(C)]
        struct SystemTime {
            w_year: u16,
            w_month: u16,
            w_day_of_week: u16,
            w_day: u16,
            w_hour: u16,
            w_minute: u16,
            w_second: u16,
            w_millis: u16,
        }
        extern "system" {
            fn GetLocalTime(st: *mut SystemTime);
        }
        let mut st = SystemTime {
            w_year: 0,
            w_month: 0,
            w_day_of_week: 0,
            w_day: 0,
            w_hour: 0,
            w_minute: 0,
            w_second: 0,
            w_millis: 0,
        };
        unsafe { GetLocalTime(&mut st) };
        return format!("{:02}:{:02}:{:02}", st.w_hour, st.w_minute, st.w_second);
    }
    #[allow(unreachable_code)]
    {
        let secs = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0);
        let s = secs % 86400;
        format!("{:02}:{:02}:{:02}", s / 3600, (s % 3600) / 60, s % 60)
    }
}

#[cfg(windows)]
fn utf8_console() {
    extern "system" {
        fn SetConsoleOutputCP(code: u32) -> i32;
        fn SetConsoleCP(code: u32) -> i32;
    }
    unsafe {
        SetConsoleOutputCP(65001);
        SetConsoleCP(65001);
    }
}
