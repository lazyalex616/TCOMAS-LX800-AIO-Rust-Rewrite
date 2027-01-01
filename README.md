# 弧光 LumaArc · TCOMAS LX800 水冷圆屏

**简体中文** · [English](README.en.md)　 |　[Windows x64](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v1.3.1/LumaArc.Desktop_1.3.1_x64-setup.exe) · [原厂素材包](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v1.2.0/TCOMAS-LX800-Stock-Media.zip) · [版本与校验值](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/latest)

用 Rust 重写的非官方 Windows 屏幕控制器。给 LX800 的 480 × 480 圆屏播放动画，在下沿排入 CPU、GPU、内存、显存占用和 GPU 温度。每 0.5 秒采集一次。关闭控制面板后，Windows 服务可以单独播放。

## LumaArc Desktop 1.3.1

安装 Windows x64 版，或在 1.3.0 的「设置」中检查更新并选择「安装并重启」。安装器会同步升级已有的 Windows 服务，保留素材、方向和启停状态。Windows 可能要求管理员确认。若服务启动或屏幕握手失败，安装器会尝试恢复旧服务。面板会提示版本差异，可在「服务」里重试「同步服务版本」。

运行和待机亮度范围为 **25%–100%**。启用息屏或关机联动后，背光降到 25%。「脱机 → 熄屏」仍可主动关闭背光。

选择石墨或青柠时钟，在首页输入 **1–30 Hz** 的整数。停止输入约 280 毫秒后自动保存。已安装服务时会直接同步，未安装时只调整预览。时钟画面保持 30 fps，视频帧率单独设置。视频预览显示首帧。

「设置」可切换简体中文和英文，默认跟随系统，其他语言回退到英文。明暗模式和强调色可跟随系统或手动指定。关闭面板后由 Windows 服务独立播放。macOS 和 Linux 仅提供预览、系统指标及偏好设置，尚未实机验证。

在 Windows 安装 Rust MSVC、WebView2、PowerShell 7、Node.js 24 和 FFmpeg 后，进入 [desktop](desktop)，运行 `npm ci`、`pwsh -File prepare.ps1`、`npm run tauri dev`。`npm test` 使用 Edge 和模拟设备数据。构建及发布见 [更新说明](desktop/README.md)。下面的下载、界面和测试数据对应旧版。

![LumaArc Desktop 首页，模拟监控数据](docs/desktop-zh.png)

![弧光中文控制面板，极夜山岚和五项实时读数](docs/LumaArc-zh.png)

## 旧版便携面板 1.2.0 使用说明

1. 解压 Windows x64 压缩包到可写目录，双击 **LumaArc.exe**。原生时钟直接可用。视频、GIF、图片和内置的三段动画需要 [FFmpeg](https://ffmpeg.org/download.html) 可执行文件在 PATH 中。转换好的 LXV 可直接播放。
2. 退出其他向同一块屏幕推送的程序。拖入视频或选一段动画，点「底栏」，从 20 fps、顺时针 90° 开始调整。顶部的 **EN** 按钮可以切换语言。
3. 点「开始推送」试播。想在开机后自动播放，进入「系统服务」点「保存并启动服务」，确认 Windows 权限提示。以后在这里保存新画面、暂停或卸载服务。已有服务运行时，控制面板只做本地预览。

**适用范围**　Windows x64，单块 TCOMAS LX800，USB `1A2C:151D`，已在 V75、V78 设备上验证播放管线。程序只控制屏幕。泵速、风扇、主板和设备固件均保持原样。电脑仍须持续发送自定义动画，停止所有播放器后由设备自行待机。

## 为什么重写

最初的问题是，关闭窗口后后台仍占着内存，退出后台后动画又停了。本项目让负责选素材的窗口、导入时的转码器和负责每帧写屏的服务各自在需要时运行。

| 原厂版本及观察 | 影响与证据范围 | 弧光的处理 |
|---|---|---|
| T’OWEI 2.1.37、2.1.43 的托盘模式隐藏 Electron 窗口，后台节流关闭 | 隔离空载时仍有 5 个进程，私有工作集合计超过 110 MiB。窗口隐藏后还有运行时与渲染器 | Win32 原生面板。独立服务只有一个播放进程，无需托盘或浏览器运行时 |
| 2.x 自定义媒体涉及视频解码、缩放、旋转、叠加及 JPEG 编码 | 中间帧和预览需要额外缓冲。单张 960 × 960 RGBA 画面约 3.52 MiB，无法据此推断缓存了整个视频 | 导入时转换为可逐帧读取的 LXV，转换完成后退出 FFmpeg。旋转缓冲复用，延迟时跳帧追赶，不积压播放队列 |
| 2.1.37 的 LX800 发送目标为 80 Hz，2.1.43 已改成 30 Hz | 连接保活和媒体帧率不同。静止或低帧率内容仍可能反复传输 | 传输目标 30 Hz，内容可选 5–30 fps，传感器单独计时 |
| 1.0.2.17 的监控循环间隔约 5 秒。2.x 部分默认采集与转发路径间隔约 3–5 秒 | 频繁重绘可能重复显示上次的缓存值，具体设置可改变周期 | 动画叠加按 500 ms 取样，时钟每秒更新。传感器缺失时显示占位 |
| 1.x 采集代码可能把 GPU 核心和显存负载写入同一字段 | 静态检查发现覆盖风险，受遍历次序影响 | 分开显示最忙 GPU 引擎的使用率和显存驻留占比 |
| 2.x 历史崩溃记录有显卡管理库内的访问异常及 Chromium 渲染器内存分配失败 | 记录可以定位异常发生处，无法单独确定根因或证明持续泄漏 | 使用 Windows 图形与系统计数器。播放路径无需 NVML、HWiNFO 或额外监控驱动 |
| 退出原厂进程后自定义视频停止 | 这种模式依赖主机持续发送。多个控制器还会争用 USB | 可选开机服务或仅本次登录后台播放。独占校验双 HID 接口，断开后服务重试 |
| [原厂固件 V78](https://tcomas.cn/FirmwareUpgradeTest) 涉及异常输入、黑屏、反复断联修复 | 这是设备端的修复，和应用内存占用分开判断 | 校验 JPEG 尺寸、长度和分片，记录握手与重连。空闲后优先从 Windows 设备树读型号，避免本机遇到的 5 秒产品名查询超时 |
| 原厂圆屏自定义模板的数据位有限 | 边角会被圆屏物理遮挡。方形预览容易误判位置 | 圆形预览和实屏共用排版，五项读数、阴影均收在半径 225 像素内，还可切换上沿或纯画面 |

## 实测数据与边界

Windows x64，16 个逻辑处理器。CPU 按整机归一，内存为进程私有工作集与私有提交均值。测试条件不同，因此表格不计算节省比例。

| 版本和场景 | 进程 | 私有工作集 | 私有提交 | 整机 CPU |
|---|---:|---:|---:|---:|
| T’OWEI 2.1.37 隔离空载 | 5 | 124.95 MiB | 190.77 MiB | 0.13% |
| T’OWEI 2.1.43 隔离空载 | 5 | 114.48 MiB | 183.58 MiB | 0.08% |
| 弧光 1.1.1 服务，V78 实机播放 3 分钟 | 1 | 6.00 MiB | 6.74 MiB | 0.474% |

原厂测试通过相同版本 Electron 加载原应用包，隐藏窗口，不连接设备，跳过采集与发送。服务测试播放 20 fps 动画并叠加实时数据，控制面板关闭，不计导入开销。180 个一秒区间都有写入，句柄从 159 到 156。360 个传感器间隔均值 500.0 ms。这次短测无法排除慢泄漏，USB 写入也不能证明屏幕持续点亮。1.2.0 增加了双语控制台，上表保留实际受测版本。

## 素材与限制

- 主包有原生时钟、晨曦微澜、极夜山岚、流光海岸。[可选原厂素材包](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v1.2.0/TCOMAS-LX800-Stock-Media.zip)解压到 EXE 所在目录，重新打开面板。保留 `presets`、`legacy`、`thumbs` 和 `extras` 的目录结构。
- 1.0.2.17 提供 18 份圆屏原件、12 张可用皮肤及 50 份辅助组件。[2.x 官方 LX800 清单](https://upgrade-1318931438.cos.ap-beijing.myqcloud.com/TCOMAS/tcomas2/resource/lx800/manifest.json)包含 20 个视频和 1 张默认图片。包内有逐文件 SHA-256 清单。辅助图层和静态示例保存在 extras，不单独列成动画。第三方素材权利归原权利人，本项目不另行授予许可。
- 12 组仪表和 12 款时钟支持动态读数或指针。天气底图没有联网天气功能。无法通过标准接口可靠读出的 CPU 和内存条温度不作猜测。未实现游戏识别、音乐律动、桌面投屏或持久烧录。
- 自定义视频和图片只在本机处理。转换上限为 512 MiB、108,000 帧。服务使用 LocalService，兼容原有服务名 `LX800Studio`。更改面板语言后，重新保存服务配置即可同步服务语言。

## 构建与排查

安装 Rust MSVC x64、Visual Studio C++ 构建工具、Windows SDK 和 PowerShell 7，在仓库根目录运行以下命令。

```powershell
cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
./build.ps1
```

生成 `dist\LumaArc\LumaArc.exe`。发布包为未签名的本地构建，下载后可用 `Get-FileHash` 比对 SHA256SUMS.txt。用 `--lang zh-CN` 或 `--lang en` 临时指定语言，`--status --report status.txt` 读取服务诊断。查看 USB 描述符可用 `--probe --report probe.txt`，实际播放期间接口可能被独占。

参考 [TCOMAS 官方软件](https://tcomas.cn/downloads)、[更新说明](https://tw.tcomastech.com/software.html)、[社区 LX800 协议实现](https://github.com/12-yuba/lx800ctl/blob/main/lx800ctl.py) 和 [Microsoft Windows Rust 绑定](https://github.com/microsoft/windows-rs)。本项目独立开发，与 TCOMAS 无隶属关系。
