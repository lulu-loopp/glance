<img src="docs/images/banner-zh.webp" width="100%"
     alt="Glance：藏在屏幕边缘的系统监控。鼠标推到边缘，面板滑出。移开即收回。名字旁边是
     磨砂玻璃外观面板的 CPU 一栏，叠在桌面上。">


[![License: MIT](https://img.shields.io/badge/license-MIT-green)](#许可证)
[![Release](https://img.shields.io/github/v/release/lulu-loopp/glance?label=release&color=blue)](https://github.com/lulu-loopp/glance/releases/latest)
[![Downloads](https://img.shields.io/github/downloads/lulu-loopp/glance/total?label=downloads&color=pink)](https://github.com/lulu-loopp/glance/releases)
[![Platform](https://img.shields.io/badge/platform-Windows%2010%20%7C%2011-8a2be2)](#安装)

Glance 是一个免费开源的 Windows 桌面工具。把鼠标推到屏幕边缘，面板滑出，电脑此刻的状态、随手要用的文件和便签、正在播放的歌都在这里。移开鼠标，面板收回。每个组件都可以放在任意一条屏幕边缘，也可以拖到桌面上成为小组件。

[在网页上试一试](https://glancepc.com/#desk) · [官网](https://glancepc.com) · [使用说明](docs/guide.zh-CN.md) · [English](README.md) · [下载](https://github.com/lulu-loopp/glance/releases/latest)（[国内镜像](https://gitee.com/lulu-loopp/glance/releases)）

![磨砂玻璃外观的 Glance 三个组件在同一块桌面上：左边缘的工作台、右边缘的监控，以及一行歌词的音乐小组件](docs/images/desktop-zh.webp)

## 功能

- **监控**：CPU、显卡、内存、网络、硬盘、主板和电池的占用、温度、功耗与风扇，温度直接从硬件传感器读取。全屏游戏运行时显示帧率、1% low 和帧时间。
- **工作台**：中转站、最近复制、最近文件、便签、待办和快捷启动。便签就是 Markdown 文件。
- **搜索与快速预览**：按 Win+Alt+Space 搜索应用、设置和所有 NTFS 磁盘上的文件，按 Ctrl+Q 无需打开程序即可预览文件。
- **音乐**：封面、播放控制和逐字亮起的歌词，可以全屏显示。
- **AI 用量**：Claude Code、Codex 等 AI 编程工具的额度、重置时间和 Token 用量，以及各 API 平台的余额。
- **磁盘整理**：用方块图显示每个文件夹占用的空间，列出最大和最久未修改的文件，集中移至回收站。
- **附近传输**：兼容 LocalSend，与手机和其他电脑互传文件和文字，也可以按 IP 地址添加设备。
- **多台电脑**：与另一台装有 Glance 的电脑配对后，在面板和小组件里切换查看它的读数、播放和音量，搜索时一起搜索它的文件并取回，在磁盘整理中查看它的磁盘。
- **设备与声音**：无线耳机、键鼠和手柄的电量，切换输出设备，分别调节每个应用的音量。
- **手机遥控**：用安卓 APP 或 iPhone 的浏览器关屏、关灯、调音量和亮度。
- **小组件与悬浮窗**：任何面板都可以拖到桌面上成为小组件，玩游戏时用悬浮窗查看帧率。
- **AI 工具接入**：Claude Code 等 AI 工具可以通过 MCP 读取 Glance 的读数和文件索引。只读，默认关闭。

每一项的详细说明和操作方法见[使用说明](docs/guide.zh-CN.md)。

![AI 用量小组件：今日 Token 用量、Claude 与 ChatGPT 的额度、按模型的用量、DeepSeek 余额和最近的会话（演示数据）](docs/images/ai-zh.webp)

![磁盘整理页：C 盘的方块图，按文件类型着色，右侧是最大的文件列表（演示数据）](docs/images/disk-zh.webp)

## 三种外观

记录纸、磨砂玻璃和 Windows 11，可选浅色、深色，或跟随壁纸亮度自动切换。界面支持中文和英文。

![三种外观（深色）：记录纸、磨砂玻璃、Windows 11](docs/images/looks-zh.webp)

## 安装

1. 从[最新版本](https://github.com/lulu-loopp/glance/releases/latest)下载 `Glance_<版本>_x64-setup.exe` 并运行。GitHub 打不开时，可以从 [Gitee 镜像](https://gitee.com/lulu-loopp/glance/releases)下载同一个安装程序。
2. 安装程序暂时没有微软签名，Windows 会将发布者显示为未知，SmartScreen 也可能提示“Windows 已保护你的电脑”。选择“更多信息”，再选择“仍要运行”。发布页上的 `SHA256SUMS.txt` 列出了每个文件的校验值。
3. Glance 第一次启动时会请求一次管理员权限，读取温度、功耗和风扇需要它，通过安装程序装好的已签名驱动 [PawnIO](https://github.com/namazso/PawnIO) 完成。此后启动不再询问。

Glance 每天检查一次更新，只安装带 Glance 签名的新版本。

## 隐私

不需要账号，没有广告，不收集个人信息。联网只用于检查更新、查找歌词、首次需要时下载文件、发送你主动提交的反馈，以及你自己开启的功能：手机遥控、附近传输，和向对应平台查询 AI 额度与余额。详见[使用说明](docs/guide.zh-CN.md#联网与隐私)。

## 硬件支持

| | 支持 | 已在真机上验证 |
|---|---|---|
| CPU | AMD Ryzen（Zen 及以后）、Intel Core | AMD Ryzen 9 9950X |
| 主板传感器 | ITE 和 Nuvoton（NCT67xx，以及微星常用的 NCT6683/6686/6687）Super I/O 芯片 | ITE IT8689E |
| 内存温度 | 带传感器的 DDR4 和 DDR5 内存条 | DDR5 |
| 显卡功耗 | NVIDIA（NVML）、AMD（ADL）独立显卡，Intel Arc（Intel 驱动库） | NVIDIA RTX 5070 Ti |
| 显存温度 | 显存为 GDDR6X 或 GDDR7 的 NVIDIA 显卡（NVAPI），以及驱动提供该读数的 AMD 和 Intel 显卡 | NVIDIA RTX 5080、RTX 5060 Ti |
| 其他读数 | 通过 Windows 获取（与任务管理器相同的数据来源） | |

笔记本的风扇和主板温度由笔记本自己的嵌入式控制器管理，Glance 暂不显示（华硕笔记本的风扇除外）。读数不对或缺少某项时，欢迎在“设置 → 通用 → 诊断信息”中发送诊断信息，或复制后附在 issue 中。

## 构建

```
cargo build --release
makensis installer\glance.nsi
```

`scripts\release.ps1` 会完成以上两步，并构建手机遥控程序（`remote\`，独立的 crate）。安卓 APP 在 `android\` 目录（`gradlew assembleRelease`，需要 JDK 17）。调试版本启动时不请求管理员权限，因此没有驱动提供的传感器读数。本页的图片由 Glance 自己绘制（`--features studio`）。

## 许可证

Glance 以 MIT 许可证发布（[LICENSE](LICENSE)）。它附带或内置的第三方软件遵循各自的许可证：PawnIO 驱动安装程序（GPL-2.0，附例外条款，源代码随每个版本一并发布）、PawnIO 模块（LGPL-2.1，源代码位于 `pawnio-modules/source`）、Archivo 和 Inter 字体（OFL 1.1），以及 Rust 依赖库，详见 [licenses/THIRD-PARTY.txt](licenses/THIRD-PARTY.txt)。
