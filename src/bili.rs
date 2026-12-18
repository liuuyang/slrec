//! B 站直播地址解析：直播间号 -> 真实 flv / hls 流地址。

use anyhow::{anyhow, Result};
use serde_json::Value;

pub const UA: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 \
(KHTML, like Gecko) Chrome/131.0.0.0 Safari/537.36";

#[derive(Clone, Copy, PartialEq)]
pub enum Kind {
    Flv,
    Hls,
}

pub struct Stream {
    pub url: String,
    pub kind: Kind,
    /// 服务端实际下发的画质码：150 高清 / 250 超清(720P) / 400 蓝光(1080P) / 10000 原画
    pub qn: u64,
}

/// 画质码 -> 人话
pub fn qn_name(qn: u64) -> &'static str {
    match qn {
        80 => "流畅",
        150 => "高清",
        250 => "超清 720P",
        400 => "蓝光 1080P",
        10000 => "原画",
        _ => "未知画质",
    }
}

pub struct RoomInfo {
    pub room_id: u64,
    pub live: bool,
    pub title: String,
    pub anchor: String,
}

/// 支持 live.bilibili.com/12345、/h5/12345、/blanc/12345、纯数字
pub fn parse_room(input: &str) -> Option<u64> {
    let s = input.trim();
    if let Ok(n) = s.parse::<u64>() {
        return Some(n);
    }
    let lower = s.to_ascii_lowercase();
    if !(lower.contains("bilibili.com") || lower.starts_with("live.")) {
        return None;
    }
    let tail = s.split('?').next().unwrap_or(s).trim_end_matches('/');
    let last = tail.rsplit('/').next()?;
    last.parse::<u64>().ok()
}

fn agent() -> ureq::Agent {
    ureq::AgentBuilder::new()
        .timeout_connect(std::time::Duration::from_secs(10))
        .timeout_read(std::time::Duration::from_secs(20))
        .build()
}

pub fn http_get_json(agent: &ureq::Agent, url: &str) -> Result<Value> {
    let mut req = agent
        .get(url)
        .set("User-Agent", UA)
        .set("Referer", "https://live.bilibili.com/");
    if let Some(c) = cookie_header() {
        req = req.set("Cookie", &c);
    }
    let text = req
        .call()
        .map_err(|e| anyhow!("请求失败：{e}"))?
        .into_string()
        .map_err(|e| anyhow!("读取响应失败：{e}"))?;
    serde_json::from_str(&text).map_err(|e| anyhow!("返回的不是 JSON：{e}"))
}

/// 用 nav 接口确认 cookie 到底有没有生效；顺带带出 uid 和昵称
pub fn check_login(cookie: &str) -> Result<(bool, u64, String, String)> {
    let a = agent();
    let mut req = a
        .get("https://api.bilibili.com/x/web-interface/nav")
        .set("User-Agent", UA)
        .set("Referer", "https://www.bilibili.com/");
    let v = if let Some(h) = normalize_cookie(cookie) {
        req = req.set("Cookie", &h);
        let text = req.call()?.into_string()?;
        serde_json::from_str::<Value>(&text)?
    } else {
        req.call()?.into_string()?.parse::<Value>()?
    };
    let d = &v["data"];
    Ok((
        d["isLogin"].as_bool().unwrap_or(false),
        d["mid"].as_u64().unwrap_or(0),
        d["uname"].as_str().unwrap_or("").to_string(),
        v["code"].to_string(),
    ))
}

fn normalize_cookie(raw: &str) -> Option<String> {
    let v = raw.trim().trim_matches(|c| c == '"' || c == '\'').trim();
    let v = v.trim_end_matches(';').trim();
    if v.is_empty() {
        return None;
    }
    if v.contains('=') {
        Some(v.to_string())
    } else {
        Some(format!("SESSDATA={v}"))
    }
}

/// 环境变量 SESSDATA（带不带 SESSDATA= 前缀都行）。有 cookie 才有原画。
pub fn cookie_header() -> Option<String> {
    normalize_cookie(&std::env::var("SESSDATA").ok()?)
}

/// 解析直播间；未开播时 stream 为 None。qn 拿不到会自动降级重试。
pub fn resolve(room: u64, qn: u32) -> Result<(RoomInfo, Option<Stream>)> {
    let a = agent();
    let mut last_err: Option<anyhow::Error> = None;

    for q in [qn, 400, 250, 150, 80] {
        let url = format!(
            "https://api.live.bilibili.com/xlive/web-room/v2/index/getRoomPlayInfo\
             ?room_id={room}&protocol=0,1&format=0,1,2&codec=0,1&qn={q}&platform=web&ptype=8"
        );
        let v = match http_get_json(&a, &url) {
            Ok(v) => v,
            Err(e) => {
                last_err = Some(e);
                continue;
            }
        };
        if v["code"].as_i64().unwrap_or(-1) != 0 {
            last_err = Some(anyhow!(
                "接口返回 {}：{}",
                v["code"],
                v["message"].as_str().unwrap_or("")
            ));
            continue;
        }
        let data = &v["data"];
        let live = data["live_status"].as_i64().unwrap_or(0) == 1;
        let room_id = data["room_id"].as_u64().unwrap_or(room);

        let (title, anchor) = meta(room_id);
        let info = RoomInfo {
            room_id,
            live,
            title,
            anchor,
        };

        if !live {
            return Ok((info, None));
        }

        if let Some(s) = pick_stream(data) {
            return Ok((info, Some(s)));
        }
        last_err = Some(anyhow!("接口没给出可用的流地址"));
    }

    Err(last_err.unwrap_or_else(|| anyhow!("解析失败")))
}

fn pick_stream(data: &Value) -> Option<Stream> {
    let streams = data
        .pointer("/playurl_info/playurl/stream")
        .and_then(|s| s.as_array())?;

    // 优先 http_stream（flv，一路到底，适合录制），没有再退回 http_hls
    for want_flv in [true, false] {
        for st in streams {
            let proto = st["protocol_name"].as_str().unwrap_or("");
            let is_flv = proto == "http_stream";
            if is_flv != want_flv {
                continue;
            }
            for fmt in st["format"].as_array().into_iter().flatten() {
                for codec in fmt["codec"].as_array().into_iter().flatten() {
                    // 新版接口把 base_url 放在 codec 里，format 上的那个是空的
                    let base = codec["base_url"]
                        .as_str()
                        .filter(|s| !s.is_empty())
                        .or_else(|| fmt["base_url"].as_str())
                        .unwrap_or("");
                    for ui in codec["url_info"].as_array().into_iter().flatten() {
                        let host = ui["host"].as_str().unwrap_or("");
                        let extra = ui["extra"].as_str().unwrap_or("");
                        if host.is_empty() || base.is_empty() {
                            continue;
                        }
                        return Some(Stream {
                            url: format!("{host}{base}{extra}"),
                            kind: if is_flv { Kind::Flv } else { Kind::Hls },
                            qn: codec["current_qn"].as_u64().unwrap_or(0),
                        });
                    }
                }
            }
        }
    }
    None
}

/// 标题和主播名拿不到就算了，不影响录制
fn meta(room: u64) -> (String, String) {
    let a = agent();
    let url = format!("https://api.live.bilibili.com/xlive/web-room/v1/index/getInfoByRoom?room_id={room}");
    let Ok(v) = http_get_json(&a, &url) else {
        return (String::new(), String::new());
    };
    let title = v
        .pointer("/data/room_info/title")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    let anchor = v
        .pointer("/data/anchor_info/base_info/uname")
        .and_then(|x| x.as_str())
        .unwrap_or("")
        .to_string();
    (title, anchor)
}
