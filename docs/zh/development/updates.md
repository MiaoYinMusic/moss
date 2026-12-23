# 更新

[English](../../en/development/updates.md)

发布版会自己更新，代码在 `crates/app/src/updates`。`scripts/release.sh` 编译时设置 `MOSS_RELEASE`。只有带着这个标记、从 app 包启动的 Moss 才启用更新。默认自己编译的不会更新。

1. 开着自动更新时，每小时通过 GitHub 的公开 API 查询最新的发布版本。关掉后，只在选 **Moss → Check for Updates…** 时查询。见[和 GitHub 的连接](#和-github-的连接)。
2. 版本号更高，就下载 zip，和 GitHub 给出的 SHA-256 比较，解压，检查签名是否完整、是不是 Moss 的团队签的，再用 `--version` 启动一次，确认它在这台 Mac 上能运行。结果放在用户设置文件夹的 `Updates` 里。
3. Moss 退出时，如果开着自动更新或用户要求安装，就等工程和插件都关好，再检查一次已下载的新版本（约 0.2 秒），然后用 `renamex_np(RENAME_SWAP)` 让新旧两个 Moss.app 交换位置，所以任何时候都有一个完整的 Moss。不能在运行时换，因为插件进程是用同一个文件启动的。
4. 下次启动时，Moss 删掉旧版本，自动打开一次 **What's New in Moss** 窗口。想再看当前版本的更新说明，选 **Moss → What's New in Moss**。

手动检查时，如果新版本已准备好，Moss 会在可滚动的窗口里显示排好版的完整更新说明。选 **Restart Now**（回车）立即重启，或选 **When I Quit** 退出时安装。按 Esc 或关闭窗口，Moss 仍按原来的更新设置处理。窗口开着时，如果这个版本被撤回，窗口会关掉；如果有更新的版本准备好了，窗口会换成新版本的说明。每个配置文件对每个版本只显示一次 What's New。

下次成功检查时，如果没有比当前版本更新的发布版，Moss 会删掉待安装的版本。在这之前退出，仍可能装上已撤回的版本。已经装上的版本不会自动退回，要再发一个版本号更高的。

## 和 GitHub 的连接

所有请求都由 `updates/release.rs` 里的 `Source::ask_github` 发出，不需要登录，也不需要 GitHub CLI。User-Agent 是 `Moss/` 加版本号，除此之外不发送关于 Moss 或用户的任何信息。地址是写死的常量，设置和环境变量都改不了。

- 每个连接都用 HTTPS，证书必须是 macOS 信任的，跳转到存放文件的服务器时也一样。`HTTPS_PROXY` 和 `ALL_PROXY` 指定的 HTTP 或 SOCKS 代理可以用，因为加密的另一端仍是 GitHub。
- 查询最多 1 分钟、2 MiB，下载最多 30 分钟、512 MiB，超过任何一个就停止。
- 不登录时，GitHub 允许同一个网络地址每小时请求 60 次。超过次数或没有网络时，自动检查不出声，一小时后再试。选 **Check for Updates…** 会说明原因。

测试用 127.0.0.1 上的 TLS 服务器代替 GitHub，它的地址是只有测试版本才有的字段。想向真正的 GitHub 查询最新版本（不下载），运行 `cargo test -p moss the_real_github_answers -- --ignored`。

0.2.8 和更早的版本通过 GitHub CLI 查询，要更新到之后的版本，仍需要 `gh` 和 `gh auth login`。`scripts/release.sh` 发布时仍用 `gh`。

## 签名验证

更新必须满足 `updates/signer.txt` 里的要求：由 Apple 发给指定团队的 Developer ID 证书签名。只有仓库的发布权限不够，还要有证书的私钥。

证书到期后，同一个团队的新证书照样有效。换团队要分两步：先用旧证书发布一个两个团队都接受的版本，等大家更新后再用新证书签名，否则已经装好的 Moss 都不会接受新版本。0.2.4 和更早的版本只检查签名是否完整。

macOS 的“App 管理”还会保护已公证的 app，不让别的团队的程序改动它。同一个团队的更新不受影响。0.2.4 没有团队，2026-12-16 在 macOS 27.0.1 上实测，它仍然能换成已公证的版本，更早的系统没有测过。

如果被拦，旧版本会留着，下次启动时说明原因，用户下载一次新版本就行。换团队之前也要这样实测。

## 签名和公证

`scripts/bundle.sh` 给所有构建打开 hardened runtime，权限在 `scripts/moss.entitlements`。插件进程和 Moss 是同一个程序，所以这些权限也要够插件用：加载别人签名的插件，运行插件自己生成的代码，让插件请求控制别的 app，使用麦克风。

在本机用 `scripts/bundle.sh` 打包的 app 只有 ad hoc 签名，权限相同，这样插件的问题不会到发布时才出现。`cargo run` 和界面测试启动的程序没有打开 hardened runtime，少了哪项权限也看不出来，所以改动权限或插件加载以后，要用打包的 app 试一遍插件和录音。`scripts/release.sh` 用证书签名，送 Apple 公证，再把公证结果钉在 app 上，所以离线的 Mac 也能打开。
