# slrec · 直播录制与切片

一个 exe 加系统中的 ffmpeg，没有 Electron、没有后台服务。
录 B 站直播间或任意 `flv` / `m3u8` 流，断线自动重连，按温度切段；录完再按静音把冷场切掉。

```
slrec.exe          1.6 MB（Rust，静态优化过）
ffmpeg.exe         外部依赖，默认去 D:\dev\ffmpeg 找
```

## 登录（SESSDATA 太长，别写命令行）

复制 SESSDATA 到剪贴板，然后：

```powershell
slrec login
# 从剪贴板取到 SESSDATA（222 字符）
# 已写入 D:\DoubaoTest\LiveRecorder\slrec.json
# isLogin = true   mid = 240784369   uname = xxx   code = 0
```

读剪贴板 → 存进自己的配置 → 当场验证，一步到位。整条 Cookie 也能直接粘，会自动只挑 `SESSDATA=` 那段。

## 配置文件

跟 exe 放一起的 `slrec.json`，第一次运行自动生成：

```json
{
  "sessdata": "",
  "out_dir": "recordings",
  "qn": 400,
  "min_qn": 400,
  "segment": 1800,
  "format": "flv",
  "ffmpeg": "",
  "noise": -35.0,
  "min_silence": 2.0,
  "min_clip": 20.0,
  "pad": 1.0
}
```

```powershell
slrec config               # 看它在哪、当前值（cookie 自动打码）
slrec config init          # 写一份默认的
slrec config --config D:\rec\b站.json   # 用另一份配置，多账号/多房间各存一套
```

优先级：**命令行 > 环境变量 `SESSDATA` > 配置文件**。

## 录制

```powershell
# B 站直播间，没开播就蹲着，开播自动开录
slrec record live.bilibili.com/6 --wait -o D:\rec\6

# 房间号也行，录一小时，每 10 分钟一个文件
slrec record 6 --duration 3600 --segment 600 -o D:\rec\6

# 任意流地址（flv / m3u8 都吃）
slrec record https://example.com/live/stream.m3u8 -o D:\rec\other
```

参数：

| 参数 | 作用 |
|---|---|
| `-o, --out` | 存到哪，默认读配置里的 `out_dir` |
| `--segment <秒>` | 每段多长，默认 1800（半小时），按时间切，避免单个文件太大 |
| `--format <flv\|ts>` | 分段容器，默认 flv（HLS 源填 ts） |
| `--qn <画质码>` | B 站画质，默认 400（蓝光 1080P，体积约原画一半）；想要原画写 `--qn 10000`，拿不到自动往下降级 |
| `--min-qn <画质码>` | 能接受的最低画质，默认 400（蓝光 1080P）；低于它直接报错退出，不偷偷录 720P |
| `--allow-lower` | 明确接受低画质时才加 |
| `--wait` | 未开播时蹲守，20 秒探一次 |
| `--duration <秒>` | 录满多久收工（会算进 ffmpeg 的 `-t`，不会多录） |
| `--cookie <SESSDATA>` | 临时换 cookie，不动配置文件 |
| `--config <路径>` | 指定配置文件 |
| `--probe` | 只解析不录：打印房间名、是否在播、协议和真实流地址（排查用） |
| `--ffmpeg <路径>` | ffmpeg 的 exe 或所在目录，默认自动找 |

画质自检（问"cookie 到底生效没有"就用它）：

```powershell
slrec check
# cookie 来源：配置文件 ...\slrec.json
# isLogin = true   mid = 240784369   uname = xxx   code = 0
```

`isLogin=false` 就是 cookie 没生效，此时接口一律按未登录处理，只给 250。

文件名形如 `rec_20261218_180844.flv`，时间来自 ffmpeg 的 `-strftime`。
运行日志同时打到控制台和当前目录的 `slrec.log`。

## 切片

按音频能量找静音，静音之间的部分就是"有内容"的候选片段：

```powershell
slrec clip D:\rec\6\rec_20261218_180844.flv -o D:\rec\6\clips
```

| 参数 | 默认 | 说明 |
|---|---|---|
| `--noise` | -35 | 音量低于这个 dB 算静音 |
| `--min-silence` | 2 | 多长的静音才切成一段（秒） |
| `--min-clip` | 20 | 短于这个的片段直接丢 |
| `--pad` | 1 | 每段前后留的余量（秒） |
| `--limit` | 50 | 最多切几段 |

输出 `clips\rec_xxx_01.mp4`、`_02.mp4`…，`-c copy` 不重新编码，快到几乎秒出。

## 批量转 MP4

录完的 `flv` / `ts` 丢进一个目录，一条命令全转：

```powershell
slrec convert D:\rec\6                          # 无损转封装，几秒一个，体积不变
slrec convert D:\rec\6 --codec nvenc --crf 30   # 用显卡重编码，快，体积能砍一半
slrec convert D:\rec\6 --delete                 # 转成功就删源文件
```

| 参数 | 默认 | 说明 |
|---|---|---|
| `--codec` | `copy` | `copy` 无损 / `x264` / `x265` / `nvenc` / `nvenc-hevc` |
| `--crf` | 23 | 越小越清晰越大；x265 建议 26 左右，nvenc 建议 28–30 |
| `--preset` | medium | x264/x265 的速度档：ultrafast … veryslow |
| `--fps` | 不变 | 改帧率，只在重编码时生效 |
| `-o, --out` | 源目录 | 转到别处 |
| `--delete` | 关 | 转成功后删掉源 flv/ts |
| `--force` | 关 | 已有同名 mp4 也重转 |
| `--recursive` | 关 | 连子目录一起 |

同一段 20 秒 1080p60 素材（11.1 MB）的实测：

| 方式 | 产物 | 耗时 | 半小时素材折算 |
|---|---|---|---|
| `copy`（默认） | 11.1 MB | < 1 秒 | 554 MB |
| `x264 --crf 28` | 7.4 MB | 25 秒 | 370 MB |
| `x265 --crf 26` | 6.9 MB | 64 秒 | 345 MB |
| `nvenc --crf 30` | 5.6 MB | 4.6 秒 | 280 MB |

GTX 960 这一档，**nvenc 是性价比最高的**：比 x264 快 5 倍、还小一点。x265 在老版本 ffmpeg 上慢得没什么必要。

## 实现要点

- **解析**：`getRoomPlayInfo` 拿 `playurl_info`，优先 `http_stream`（flv，一路到底好录），没有再退回 `http_hls`。
  接口把 `base_url` 放在 `codec` 里而不是 `format` 上，这里取的是 codec 层的。
- **重连**：ffmpeg 退出就重新解析地址再起，不是拿旧地址硬重试 —— B 站的流地址带 token，会过期。
- **画质降级**：先按 `qn`（默认 400）请求，接口不给就依次退到 250 / 150 / 80，不会因为要不到原画就整场失败。
- **cookie**：只发给 `bilibili` / `bilivideo` 域名，第三方流不会把你登录态带出去。裸值会自动补 `SESSDATA=`。
- **时长**：`--duration` 会折算成 ffmpeg 的 `-t`，到点自己收尾，不会因为循环而多录一轮。
- **切片**：`silencedetect` 解析 `silence_start` / `silence_end`，取补集、合并 1.5 秒内的碎段，再按 `-ss` + `-c copy` 切。

## 下一步（自动剪辑往哪走）

现在这一版是"切掉冷场"，属于最便宜的一层。真要做精彩片段，评分信号可以逐层加：

1. **弹幕密度**：B 站有弹幕接口，按时间轴统计条数，峰值处就是高能段 —— 比纯音频准得多，也不需要模型。
2. **ASR + 关键词**：whisper.cpp 本地转写，命中"牛啊""翻盘""666"这类词加权。
3. **画面动作**：抽帧算画面差分，团战/大招阶段画面变化剧烈。
4. **LLM 打分**：把转写文本按窗口丢给模型，让它挑"适合发短视频的段落"，输出时间区间。

评分层只要产出一份 `[(start, end, score)]`，后面的剪切和导出完全复用 `clip` 的路径，不用改。

## 已知限制

- 抖音、Twitch 还没做：抖音 webcast 要 `a_bogus` 签名，Twitch 要走 GQL 拿 token，都不是改一行的事。
- 只做"录制 + 切段 + 转 mp4"，没有封面、没有上传。
- ffmpeg 是 2018 年的构建（`N-92722`），能用，但新编码（AV1 直播等）可能不支持，换新版 ffmpeg 即可。
- **画质**：默认 `--min-qn 400`（1080P），拿不到就报错退出，想凑合录低画质得显式加 `--allow-lower`。
- 录制靠 CDN 长连接，B 站偶尔几十秒就断一次，属正常现象：断了会重新解析地址接上，
  代价是一个文件被切成几段（录完 `slrec convert` 批量转 mp4，或先用 `clip` 处理）。
