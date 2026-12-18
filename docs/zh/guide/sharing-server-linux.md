# 在自己的 Linux 机器上分享 Moss 工程

[English](../../en/guide/sharing-server-linux.md)

这份教程写给想在 Linux 上长期运行分享服务器的人。它用 Tailscale Funnel 把连接转到本机的 Moss 服务。

没有 Linux 机器时，服务器也可以直接放在自己的 Mac 上，见[架一台分享服务器](sharing-server.md)。

让一台常开的 Ubuntu 机器运行 `moss-server`。工程同步完成后，你可以关掉 Mac 上的 Moss，朋友仍能用邀请打开工程、上传修改。朋友只需要兼容版本的 Moss，不需要安装 Tailscale 或加入你的 tailnet。

每台 Mac 先通过公网入口找到你的服务器。核对邀请或服务器密钥后，Moss 会尝试用加密的 UDP 连接直达服务器。直连成功后，修改和录音就不用绕经入口了。如果两边的网络不允许直连，Moss 会通过入口中转，邀请和操作都不变。不用在路由器上开放新端口，也不用改防火墙。

下面用 Tailscale Funnel 做入口，仍然把 8443 转到 `127.0.0.1:18795`。也可以用自己的 HTTPS 或 TLS 入口，在服务器上终止 TLS，再把流量转到这个端口。

请保留授权头并允许 WebSocket 升级。要兼容旧版 Moss 和下文的命令行检查，还要能原样转发 TLS 解密后的 TCP 数据。命令行检查不接受 443 端口，入口请换用别的端口，或在 Moss 里检查。请勿记录授权头或请求内容。

先确认服务器版本支持 `--direct`、`--key-file`、`--project-gb`、`--project-changes` 和 `--check`，两台 Mac 的 Moss 都支持 `moss+tls://` 邀请和工程空间不足提示。

安装脚本会拒绝缺少直连、密钥或协议检查选项的版本，也会检查用法说明中是否写明了 Landlock 和 seccomp 隔离。

## 预留端口并允许 Funnel

下列命令都在 Mac 的仓库根目录执行。把 `<ssh-host>` 换成 SSH 配置里的别名，把 `<machine>.<tailnet>.ts.net` 换成 Tailscale 显示的完整机器名。保留命令里的引号。

- 服务器用 Ubuntu 24.04 x86_64，已登录 Tailscale，SSH 用户能运行 Docker、`systemctl --user` 和 Funnel。需要 Python 3、`ss`、`timeout`、`openssl` 和 `tar`，无需在机器上安装 Rust。
- Mac 要有仓库指定的 Rust 工具链、本机 Cargo 缓存里的依赖、Python 3 和 OpenSSL 3 或 4。检查脚本会优先使用 Apple silicon 上 Homebrew 的 OpenSSL 3。
- 请 tailnet 管理员在策略文件里给这台机器加上 `funnel` 节点属性。有标签的机器用它的标签作目标。也可以在第一次启用时把命令打印的授权链接交给管理员批准，批准后重跑安装命令。

安装脚本以 SSH 用户的身份修改 Tailscale 设置。如果开启 Funnel 时提示 `Access denied: serve config denied`，请机器管理员执行一次下面的命令，再重跑安装命令。之后这个用户不用 sudo 就能更改这台机器的 Tailscale 设置。

```sh
ssh -t '<ssh-host>' 'sudo tailscale set --operator="$(id -un)"'
```

先查看已有的入口，确认 **8443 专供 Moss**。如果已有其他用途，请停在这里。只有安装脚本开启的 8443 转发才能自动关闭。

```sh
ssh '<ssh-host>' 'tailscale funnel status'
```

**不要用 443。** 很多机器的 443 上已有仅供 tailnet 使用的服务，在这个端口启用 Funnel 会把它们全部公开。下面的命令只改 8443。

## 构建并安装

```sh
scripts/relay/build-linux.sh '<ssh-host>'
ssh '<ssh-host>' 'loginctl enable-linger "$(id -un)"'
scripts/relay/install.sh '<ssh-host>' --funnel
```

构建脚本只打包 `crates/sharing`、`crates/sharing-network`、精简工作区、工具链配置和锁定的依赖缓存。服务器第一次运行可能需要拉取对应版本的官方 Rust Docker 镜像。

为兼容 Snap 版 Docker，脚本在服务器的 `~/moss-relay/build.XXXXXXXX` 下创建临时工作区，结束时清理。容器按 SSH 用户的 UID 和 GID 离线编译，二进制放在 `~/moss-relay/bin/moss-server`。

若提示缺少缓存，请在有完整依赖缓存的 Mac 上重试。

`moss-server` 用 `--key-file <文件>` 读取创建工程所需的密钥。服务默认限制数据目录总量为 50 GB（`--max-gb`），每个工程为 10 GB（`--project-gb`），并保留 5 GB 磁盘可用空间（`--reserve-gb`）。

每个工程默认最多保存 1,000,000 条修改（`--project-changes <n>`）。如需调整，在 `scripts/relay/moss-relay.service` 的 `ExecStart` 行末加上对应选项和整数值，例如 `--project-gb 15`，再运行安装脚本。

每个工程默认最多同时有 8 个连接（`--project-connections <n>`），整台服务器最多 32 个。语音通话另外计数，上限相同：每个工程最多 8 个通话连接，整台服务器最多 32 个。

所以工程坐满时，每个人仍然可以通话。服务配置里的 `TasksMax=288` 已经算上了这些通话连接。如果只替换程序，没有用安装脚本更新服务配置，旧的 `TasksMax=224` 仍然有效，人很多时新连接可能会失败。

安装脚本默认启用 `--direct`。服务器启动后会通过 UDP 向 iroh 的几台公共服务器查询自己的公网地址。Mac 第一次拿到直连信息时也会这样做。每一端在 IPv4 和 IPv6 上各保留至多一条查询连接，空闲时每 25 秒发一次保活包。

约每五分钟，或检测到网络有较大变化时，双方会各自重新查询并更换连接。即使没有人在线，服务器仍会查询。Mac 关掉工程后也可能继续查询，直到退出 Moss。

公共服务器能看到公网 IP、端口、连接时间和 QUIC 连接标识。查询不发送服务器或 Mac 在 Moss 中的公钥，也不发送邀请、服务器密钥或中转令牌。两端都不会连到 iroh 的公共中转服务。需要中转时，修改和录音只经过你自己的入口和中转。

- 如果不想让服务器查询，在 `ExecStart` 行末加上 `--direct-lookup none`，再运行安装脚本。仍可尝试局域网直连，跨网络时可能需要中转。恢复默认设置用 `--direct-lookup iroh`。
- 这个选项只管服务器。要让连接这台服务器的 Mac 也沿用原来的方式，请从服务配置中去掉 `--direct` 和 `--direct-lookup` 及其参数，重新安装并重启两端的 Moss。这样分享时所有数据都经过入口。Mac 连接其他支持直连的服务器时仍会查询。

安装脚本创建 `~/moss-relay/data` 和仅本人可读写的 `~/moss-relay/key`，保留已有密钥，启用 systemd 用户服务。脚本核对 `127.0.0.1:18795` 的监听进程，确认服务的其他 TCP 端口也只在回环地址上监听，并在服务器上运行 `~/moss-relay/bin/moss-server --check 127.0.0.1:18795`，等待服务完成启动并正确回答协议检查。

每次启动或回滚时，查询服务进程、核对监听端口和检查协议合计最多等 30 秒。探测命令超时后，脚本再给它 1 秒退出，随后强制结束。指定了 `--funnel` 时，检查通过后脚本会执行以下两条命令并显示状态（无需另跑）。

```sh
tailscale funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795
tailscale funnel status --json
```

安装脚本在启停服务前检查 8443。开启 Funnel 后，脚本核对 TLS 主机名、公开的主机名和转发目标，在 `~/moss-relay/funnel` 记录一行 `<machine>.<tailnet>.ts.net:8443 tcp://127.0.0.1:18795`。

请保留这个文件。旧版的空文件不能证明规则归属。升级时如有空文件，请先手动核实并关闭自己的规则，确认 8443 已空闲，再带 `--funnel` 安装。

省略 `--funnel` 不会新增公网入口。更新已有公网服务时，无论是否带这个参数，脚本都会先备份运行中的程序和服务配置，关闭并确认移除了自己的规则，再重启。新版本启动或检查失败时，脚本会尝试恢复旧版本。

旧版本也要通过相同的监听和协议检查，且用法说明中写明了 Landlock 和 seccomp 隔离，才会恢复转发。如果只缺少隔离说明，旧版本会留在回环地址上运行，Funnel 保持关闭。

如果旧版本不支持 `--check` 或检查仍未通过，8443 会保持关闭。请检查服务日志，修复后带 `--funnel` 重新安装。

安装前运行 `loginctl enable-linger`，让服务在退出 SSH 后继续运行，并在开机时启动。新建或更新公网服务时，脚本会在移除原有规则和重启服务前确认该用户的 `Linger` 为 `yes`。

如果未开启或查询超时，脚本会保留原来的服务和转发规则。如果没有权限，请机器管理员为该登录用户开启 linger，再带 `--funnel` 重新安装。

## 从 Mac 检查，再分享

```sh
scripts/relay/check.sh '<machine>.<tailnet>.ts.net:8443'
```

先看证书是否可信且匹配机器名，再看是否收到 Moss 的回答。脚本发送协议 2 的 `CHECK_SERVER` 探测请求，只有收到 `Checked` 才算成功。Moss 里的 **Check** 和 **Check & Add** 有密钥时会检查创建工程的权限（`CHECK_KEY`），没有密钥时才检查服务器（`CHECK_SERVER`）。新版入口可以直接回答，旧服务器需要相应的协议探测请求。

它不会创建工程，也不能验证密钥或实际同步速度。证书检查失败时核对名称、端口和 Funnel 状态。证书通过但 Moss 没有回答时，检查转发目标和服务日志。

```sh
ssh '<ssh-host>' 'tailscale funnel status'
ssh '<ssh-host>' 'systemctl --user status moss-relay.service'
ssh '<ssh-host>' 'journalctl --user -u moss-relay.service -n 50 --no-pager'
```

在没有录屏、无人旁观时单独读取密钥。

```sh
ssh '<ssh-host>' 'cat ~/moss-relay/key; echo'
```

1. 在自己的 Moss 打开 **Settings → Sharing**，点 **Add Server…**。
2. 填入地址 `<machine>.<tailnet>.ts.net:8443`（不要加协议前缀）和刚才显示的 64 位十六进制密钥。点 **Check & Add**。第一台服务器通常会自动成为 **Share projects through** 的选择。上次选择保存失败时需要重新选择。可以添加多台，最多 16 台。
3. 打开一个小工程，点 **Share**。勾选 **Show in the server's session list** 时，所有加入这台服务器的人都能看到并打开它。去掉勾选就只有拿到邀请的人能加入。点 **Share** 确认。以后随时可以改。
4. 让朋友加入，有两种办法：
   - **加入整台服务器：** 在 **Settings → Sharing** 点这台服务器的 **Copy Link**，私下发给朋友。链接形如 `moss+server://<machine>.<tailnet>.ts.net:8443/<key>`，里面就是服务器密钥。朋友在启动窗口的 **Join** 页粘贴一次，以后就能看到列表里的工程和在线的人，双击打开。朋友也能在这台服务器上分享新工程。
   - **只加入一个工程：** 等修改和录音上传完成、邀请出现后，在 **Share** 里点 **Copy**，把形如 `moss+tls://<machine>.<tailnet>.ts.net:8443/<project>/<secret>` 的邀请发给朋友。朋友在 **Join** 页粘贴，点 **Continue**，给本地副本取名后点 **Join**。
5. 等音频上传完成，再关掉你的 Moss，试试朋友能否重新打开工程。

连接后，**Share** 会显示现在是直连（**Direct connection to the server.**）还是经过入口（**Through the server’s entrance. Large files can take longer.**）。

以前分享的工程不会自动进入列表，需要在 **Share** 里勾选。0.2.2 不认识服务器链接和列表，仍可以用邀请加入。

Moss 在本机配置中按工程和服务器记录已上传、已下载和上传失败的文件。再次打开或点 **Try Again** 时，Moss 会先发送新文件，再在后台核对旧文件。连接中、离线或被拒绝连接时，Moss 也会检查本机媒体文件夹。

如果检查失败，Moss 会提示原因并重试。关闭工程前请等录音写完、导入结束，再确认没有待传文件。

如果服务器拒绝某个文件，或 Moss 跳过了硬链接、符号链接，**Share** 会显示文件名和原因。其他文件和修改发完后仍可复制邀请，但朋友可能听不到相关录音。请按提示腾出空间或换成普通文件，然后重新打开工程。

工程连接数达到上限时，Moss 会自动重试，间隔逐渐增加到 5 秒。通话人数达到上限时也一样，工程照常同步。已有邀请的工程离线或被拒绝连接时，也可以在 **Share** 中点 **Try Again**。邀请或创建密钥有误时，Moss 不会自动重试。

Moss 会分别提示空间不足和工程修改条数达到上限。两种情况下，已有的修改和录音仍会下载，新修改留在本机，问题解决后会按顺序补发。

- `This project has reached its space on the sharing server. Ask the server's owner.` 表示工程空间不足，请提高 `--project-gb`。

  如果还有空间，请检查工程是否已达到 20,000 个媒体文件的上限（未传完的文件也算在内）。
- `The sharing server is full. Ask its owner to make room.` 表示服务器空间不足。请腾出磁盘空间，或按需要提高 `--max-gb`。
- `This project has reached its change limit on the sharing server. Ask the server’s owner to raise it.` 表示工程修改条数达到上限。

  请提高 `--project-changes`，例如设为 `--project-changes 2000000`。腾出磁盘空间无法增加可保存的修改条数。

调整限额后重新运行安装脚本，让服务重启。请同时更新服务器和两台 Mac 上的 Moss。

首次打开别人交来的工程文件夹时，如果其中保存了远程邀请，Moss 会先询问是否连接。选 **Stay Offline** 可以离线工作，之后可从 **Share** 重新确认。选择按工程 ID 和服务器地址保存在本机配置里。

未完成的导入只从本机配置恢复。Moss 会忽略工程内旧的 `unfinished/imports.txt` 并提示一次，需要的文件请重新导入。

在设置里点 **Remove** 只会让这台 Mac 忘记服务器，已有分享沿用各自的服务器。选择服务器或 **This Mac only** 后，如果设置没能保存，Moss 会停用新建分享，直到保存成功。

只有经过 Funnel 中转时，传输速度才受 Funnel 的带宽限制。Tailscale 没有公布具体数值。2026 年 12 月实测，所有连接合计约 25 Mbit/s，而两端网络都快得多。

Moss 用 32 位浮点录音，3 分钟的 48 kHz 立体声约 69 MB，需要 22 秒左右。多人同时传输会分摊这个速度。修改不受影响，约 0.06 秒到达对方。直连时没有这个限制：同一天在同一个局域网里，100 MB 上传约 3 秒，下载约 1.5 秒，修改约 6 毫秒到达对方。

跨网络直连的速度取决于两边的线路。如果 **Share** 一直显示经过入口，说明两边的网络不允许直连，可以考虑 Tailscale 节点共享。朋友需要一个免费的 Tailscale 账号，可以访问你共享的机器，无需加入你的 tailnet。

## 数据和权限

启用 `--direct` 后，同一个 systemd 服务会运行两个 `moss-server` 进程。一个负责保存工程，另一个负责网络连接。任一个进程退出，另一个也会退出，systemd 会一起重启它们。

- Linux 服务器需要 6.2 或更新的内核，启用 Landlock（ABI 3 或更新）和 seccomp。任何一项限制未能生效，服务都会拒绝启动。
- 主进程读取服务器密钥，绑定入口和系统分配的回环端口，启动子进程后再隔离自己。它在回环端口上接收请求，核对邀请和密钥，读写 `~/moss-relay/data`，还可读取 `/dev/urandom`。隔离后不能新建套接字、主动连接其他服务或执行其他程序。
- 网络子进程在 `127.0.0.1:18795` 接收入口转来的连接，向主进程核对权限，负责直连和中转。直连和中转的数据在网络进程里都是明文。**如果有人控制了网络进程，就能查看、篡改或截留连接中传递的修改、录音、成员信息和邀请。**

  对方还可以拿到进程内的 `door.key`、中转令牌和成员发来的服务器密钥，用拿到的凭据冒充成员向主进程读写工程。
- 隔离后，网络进程不能直接读写工程文件、执行其他程序或新建通往本机服务的 Unix 套接字。它可以打开 `/etc` 下的 `hosts`、`resolv.conf`、`nsswitch.conf`、`host.conf` 和 `gai.conf` 来读取名称解析配置。

  系统可能会用新文件替换 `resolv.conf`，所以网络进程还能读取 `resolv.conf` 实际所在文件夹（含子文件夹）里服务用户有权读取的文件：Ubuntu 默认是 `/run/systemd/resolve`。如果 `resolv.conf` 是 `/etc` 里的普通文件，就是整个 `/etc`。

  只有 `/etc` 本身或 `/run` 里的子文件夹会这样放开。`resolv.conf` 在别处，或服务以 root 运行时（root 不受文件权限限制），仍只允许上面几个文件，系统替换 `resolv.conf` 后要重启服务才能再查询域名。

  数据目录或服务器密钥在这个文件夹里时，服务会拒绝启动。
- 网络进程仍可收发 UDP。Landlock ABI 4 及以上禁止它再绑定 TCP 端口，只允许它连接主进程和内部中转的两个 TCP 端口。默认的 `iroh` 模式还允许 53（查询域名），`none` 模式不允许。

  限制只看端口号，不看目标地址。被控制的进程可以向任意主机的这些端口或通过 UDP 发送数据。**ABI 3 不限制 TCP 绑定和连接，网络进程可以连接本机和其他机器的任意 TCP 端口。**
- 首次启动时，主进程会在数据目录里生成仅本人可读写的 `door.key`，用于识别这台服务器。请随工程备份，勿发给朋友，也不要把它填进 Moss 的 **Key**。
- **只在可信的机器上部署，并确保所有能登录的人都可信。** 服务停止时，任何能登录的人都可能抢占 18795，收到朋友经 Funnel 发来的明文数据。手动停服前，先关闭 8443 的转发并确认规则已消失。
- 8443 对整个互联网开放。任何拿到邀请的人都能加入并编辑邀请对应的那一个工程。请勿把邀请贴到日志、工单或公开聊天中。
- 只有持有服务器密钥（或服务器链接）的人才能创建工程和查看列表，并能打开列表里的所有工程。凭邀请加入一个工程无需这个密钥。更换服务器密钥后，旧的服务器链接失效，已发出的工程邀请和已经加入的人不受影响。
- **服务器的主人能听到通话。** 语音在线路上是加密的（Funnel 的 TLS 或直连的 QUIC），但没有端到端加密：经过服务器时，两个进程都能看到未加密的语音数据。控制了服务器或其中一个进程的人可以听到、篡改或冒充通话。请只在信任的服务器上通话。
- 服务器只转发语音，不录音，也不写入磁盘。日志只记录某个工程有人加入或离开了通话，不记录是谁，也不记录谁的麦克风开着。
- 拿到邀请的人可以用任何名字，所以光看通话名单，没法确认谁在听。
- Funnel 用 Let's Encrypt 证书提供 TLS。TLS 在这台机器上的 `tailscaled` 结束，再通过回环地址用明文 TCP 转给 `moss-server`。不要把 18795 转发到外网。
- 服务器把工程和音频以明文存放在磁盘上。请保护主机、磁盘和备份，定期备份 `~/moss-relay/data` 和密钥。

**不支持用旧备份恢复服务器的数据目录 `~/moss-relay/data`。** 回退到较早的版本可能让同一工程的修改历史分叉，也可能让 Moss 仍显示同步完成，却看不出服务器已经丢失了录音。

如果服务器丢失了数据，请停止使用原来的邀请。Moss 在每台 Mac 上都保留本机的全部工程数据。请先核对各自的修改和录音，在有完整副本的 Mac 上选择 **File → Save As…**（另存为），把副本作为新工程重新分享，再把新邀请发给合作者。

## 更新、暂停和卸载

Moss 更改同步协议时，先让双方完成同步，暂停分享，备份服务器数据和密钥。用与双方客户端匹配的代码重新构建并安装。构建成功后，脚本先把当前程序保存在 `~/moss-relay/bin/moss-server.previous`，再替换程序。

连续构建时会保留第一份副本，避免用未经验证的版本覆盖它。即使按下面的步骤提前停服，安装脚本也能用这份副本和原服务配置回滚。启动、协议检查或最后一次监听进程核对失败时会尝试回滚。回滚只恢复程序和服务配置，数据和密钥仍沿用原文件。

安装成功或成功回滚后，脚本会清理程序副本。

**语音通话需要先更新服务器。** 服务器还是旧版本时，新版 Moss 会提示服务器太旧，不能通话，工程和录音照常同步。旧版 Moss 可以继续使用新服务器，只是没有通话。请重跑下面的构建和安装命令，不要只替换程序，这样服务配置也会更新。

```sh
ssh '<ssh-host>' 'tailscale funnel --tls-terminated-tcp=8443 off'
ssh '<ssh-host>' 'tailscale funnel status'
# 确认 8443 的规则已消失后再继续
ssh '<ssh-host>' 'systemctl --user stop moss-relay.service'
# 在服务器上完成备份后继续
scripts/relay/build-linux.sh '<ssh-host>'
ssh '<ssh-host>' 'loginctl enable-linger "$(id -un)"'
scripts/relay/install.sh '<ssh-host>' --funnel
scripts/relay/check.sh '<machine>.<tailnet>.ts.net:8443'
```

只想关闭公网入口时，执行上面第一行即可。已经直连的成员仍能继续同步。要暂停全部分享，请同时停止服务。恢复时重跑带 `--funnel` 的安装命令。

卸载时，脚本只在主机名、8443 端口和转发目标都与安装记录相符时关闭该规则。确认 8443 已空闲后，脚本才会停止并禁用用户服务，卸载程序，保留工程和密钥。若缺少 Tailscale、状态不明、规则不属于 Moss 或关闭失败，服务会保留。

请先用 `tailscale funnel status` 核实规则归属并处理 8443，再重试。

```sh
scripts/relay/uninstall.sh '<ssh-host>'
```

只有确定要**永久删除服务器上的全部 Moss 工程和创建密钥**时，才用下面的命令代替上面的卸载命令。已下载到各台 Mac 的副本仍会保留。

```sh
scripts/relay/uninstall.sh '<ssh-host>' --delete-data
```

## 只在 Mac 上试跑

下面两条命令无需 SSH。第一条在 Mac 上编译同一个精简工作区，启用仅供回环测试的 `test-relay`。这份程序只用来试跑，直连测试需指定 `--direct-lookup none`。第二条用临时目录启动服务器，在本机回环地址上测试 TLS 转发、证书名称错误和后端回答错误，最后停止服务器。

```sh
scripts/relay/build-linux.sh --local
python3 scripts/relay/test-local.py
```

开发测试中，`state` 默认省略邀请。双人脚本 `run-two-windows.sh` 为需要完整邀请的测试自动把 `MOSS_DRIVE_INCLUDE_INVITE` 设为 1，运行 `server.py` 时设为 0。手动设置时请仅为这一次运行设置。下面的例子中脚本已自动设置，命令开头的变量可以省略： `MOSS_DRIVE_INCLUDE_INVITE=1 scripts/ui-tests/run-two-windows.sh target/pair scripts/ui-tests/regions.py`。

脚本读取邀请后会从状态文件里删掉这一行。请勿公开测试目录。
