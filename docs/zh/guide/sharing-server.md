# 设置共享服务器

[English](../../en/guide/sharing-server.md)

有了共享服务器，别的电脑上的人就能和你一起做同一个项目。你共享的每个项目，服务器上都有一份副本。服务器只要一台，其他人只需要装 Moss。

不用另外准备一台电脑。从 0.2.6 起，Moss 自带服务器程序，可以直接在你自己的 Mac 上运行。

| 服务器放在哪 | 别人怎么连进来 | 适合谁 |
|---|---|---|
| 你的 Mac | [Tailscale](#用-tailscale) | 想要最省事的办法。路由器不用改。 |
| 你的 Mac | [自己的域名（DDNS）加路由器端口](#用自己的域名ddns) | 有公网 IP，又不想用 Tailscale。 |
| 一台一直开着的 Linux 电脑 | Tailscale | 想让别人在你的 Mac 关机时也能同步。请看 [Linux 教程](sharing-server-linux.md)。 |

服务器放在自己的 Mac 上时，只有这台 Mac 开着、没睡眠、已登录，别人才连得上。其余时间大家可以继续改自己的副本，服务器回来后 Moss 会自动同步。

## 在 Mac 上启动服务器

先把 Moss 放进“应用程序”文件夹。打开**终端**，把下面几段依次粘贴进去，每段粘贴后按回车。

建一个文件夹，生成密钥：

```sh
mkdir -p ~/moss-server ~/Library/LaunchAgents
chmod 700 ~/moss-server
test -e ~/moss-server/key || (umask 077; openssl rand -hex 32 > ~/moss-server/key)
```

让 macOS 在你登录时启动服务器：

```sh
cat > ~/Library/LaunchAgents/com.miaoyinmusic.moss-server.plist <<EOF
<?xml version="1.0" encoding="UTF-8"?>
<!DOCTYPE plist PUBLIC "-//Apple//DTD PLIST 1.0//EN" "http://www.apple.com/DTDs/PropertyList-1.0.dtd">
<plist version="1.0">
<dict>
  <key>Label</key><string>com.miaoyinmusic.moss-server</string>
  <key>ProgramArguments</key>
  <array>
    <string>/Applications/Moss.app/Contents/MacOS/moss-server</string>
    <string>$HOME/moss-server/data</string>
    <string>127.0.0.1:18795</string>
    <string>--direct</string>
    <string>--key-file</string><string>$HOME/moss-server/key</string>
  </array>
  <key>RunAtLoad</key><true/>
  <key>KeepAlive</key><true/>
  <key>Umask</key><integer>63</integer>
  <key>StandardOutPath</key><string>$HOME/moss-server/log.txt</string>
  <key>StandardErrorPath</key><string>$HOME/moss-server/log.txt</string>
</dict>
</plist>
EOF
launchctl bootstrap gui/$(id -u) ~/Library/LaunchAgents/com.miaoyinmusic.moss-server.plist
```

检查一下：

```sh
/Applications/Moss.app/Contents/MacOS/moss-server --check 127.0.0.1:18795
```

应该显示 `Moss sharing server ready at 127.0.0.1:18795.`。没有的话等 10 秒再试一次，还不行就看 `~/moss-server/log.txt`。

别让 Mac 睡眠：

- 台式 Mac：打开**系统设置 → 能源**，开启**显示器关闭时，防止自动进入睡眠**。
- 笔记本：接上电源，打开**系统设置 → 电池 → 选项**，开启**使用电源适配器供电且显示器关闭时，防止自动进入睡眠**。不要合上盖子。

macOS 可能会提示添加了一个后台项目，那就是这个服务器。

到这里，只有你自己的 Mac 能连上服务器。下面两种办法**选一种**，让别人也能连。

## 用 Tailscale

[Tailscale](https://tailscale.com) 会给你的 Mac 一个公网地址和证书，这个功能叫 Funnel。只有你需要注册 Tailscale，别人不用。个人使用有免费版。

1. 从官网[安装 Tailscale](https://tailscale.com/download) 并登录。
2. 在终端里粘贴：

   ```sh
   /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795
   ```

   第一次会显示一个链接。打开它，允许 Funnel。如果命令已经停了，再粘贴一次。
3. 查看这台 Mac 的名字：

   ```sh
   /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel status
   ```

   服务器地址就是这个名字加端口，形如 `<machine>.<tailnet>.ts.net:8443`。
4. 打开[设备列表](https://login.tailscale.com/admin/machines)，在这台 Mac 的菜单里选 **Disable Key Expiry**。不选的话，大约 180 天后别人就连不上了。

新名字最多要等 10 分钟才能在各处生效。接着看[从外面检查](#从外面检查)。

## 用自己的域名（DDNS）

你需要一个始终指向你家的域名，还要在路由器上开放一个端口。

1. **确认有公网 IP。** 在路由器里找到 WAN 地址，和网上“查询我的 IP”显示的地址比较。两者不同，或者路由器显示的地址以 `10.`、`192.168.`、`172.16.` 到 `172.31.`、`100.64.` 到 `100.127.` 开头，说明运营商没有给你公网 IP。

   这时请用 Tailscale。有些运营商会封掉家庭宽带的 443 端口，中国大陆很常见。如果[从外面检查](#从外面检查)因此不通，也请用 Tailscale。
2. **准备域名。** 用一个 DDNS 服务，或者路由器自带的 DDNS。你的 IP 变了，它要能自动更新。下面用 `studio.moss.test` 举例。
3. **开放端口。** 在路由器里给这台 Mac 固定一个局域网地址，再把 TCP 端口 `443` 转发到 Mac 的 `443`。不要转发 `18795`，那个端口没有加密。
4. **安装 Caddy。** 它会自动申请和更新证书。如果你已经在用 Caddy，把下面从 `studio.moss.test {` 到 `}` 的三行加进自己的 Caddyfile，然后只运行最后一条命令。

   没用过的话，先装好 [Homebrew](https://brew.sh)，再粘贴下面的命令，把域名换成你自己的：

   ```sh
   brew install caddy
   cat > "$(brew --prefix)/etc/Caddyfile" <<EOF
   studio.moss.test {
       reverse_proxy 127.0.0.1:18795
   }
   EOF
   brew services restart caddy
   ```

   macOS 问是否允许 Caddy 接受传入连接时，选允许。

服务器地址就是域名加端口，例如 `studio.moss.test:443`。

有些路由器不让家里的 Mac 访问自己的公网域名。如果从外面连得上，偏偏这台 Mac 自己连不上，就把下面的示例域名换成自己的，再在这台 Mac 上粘贴：

```sh
echo "127.0.0.1 studio.moss.test" | sudo tee -a /etc/hosts
```

用 Caddy 时，每个人的 Moss 都要是 0.2.3 或更高的版本。

## 从外面检查

关掉手机的 Wi-Fi 和 Tailscale，用手机浏览器打开下面的地址，把前半段换成你的服务器地址：

```
https://studio.moss.test:8443/.well-known/moss
```

页面应该显示 `{"moss":1}`。

## 在 Moss 里添加服务器

1. 在 Moss 里打开**设置 → 共享**，点**添加服务器…**，填服务器地址。
2. 在终端里复制密钥：

   ```sh
   pbcopy < ~/moss-server/key
   ```

3. 回到 Moss，在**密钥**旁边点**粘贴**，再点**检查并添加**。确认**共享项目时使用**选中了这台服务器。
4. 回到项目，点右上角的**共享**，在对话框里再点**共享**。

如果当前这份 Moss 正在本机共享这个项目，选好服务器后，点**通过服务器共享…**，再点**通过服务器共享**确认。项目会搬到服务器上，并生成一个新邀请。

已停止共享的项目在搬家前，可能会短暂恢复本机共享来同步改动。如果在新服务器接收项目之前搬家失败或关闭项目，共享会恢复到停止状态。

如果刚打开项目就这样做，或者搬家失败后马上再试，Moss 最多先等 6 秒，让其他人重新连上，把这段时间做的编辑传过来。如果已经连上的人里有人做过和别人冲突的编辑，对方的 Moss 要先把它收回或重新做一次。对方正在录音时，要等录完才行，Moss 最多为此等 10 秒。如果那时对方还在录，项目就留在这台 Mac 上。等对方录完再试。项目搬走时还没传到的内容，比如还没录完的录音，只留在对方自己的副本里。

## 邀请别人

- **只邀请进一个项目：** 点**共享**，再点**拷贝**，把邀请发给对方。对方打开 Moss，选**加入**，粘贴邀请。
- **邀请进整台服务器：** 在**设置 → 共享**里点服务器旁边的**拷贝链接**。拿到这个链接的人可以打开列表里的所有项目，也可以在你的服务器上共享新项目。只发给你信任的人。

**通过独立服务器共享的项目，其邀请一直有效：** 只要项目还在那台服务器上，拿着邀请的人就能打开和修改它。**离开…** 只断开你自己这份副本，**移到废纸篓…** 也只移走你的副本。Moss 不能收回邀请。后面的改动不想再让他们看到，就选**文件 → 保存为…**，再共享新项目，它有自己的邀请。

**不通过服务器，直接在自己的 Mac 上共享：** 只有这台 Mac 上的其他窗口和用户能加入，而且项目必须处于打开和共享状态。**停止共享…** 会断开其他窗口。他们可以继续编辑自己的副本。你在这台 Mac 上再次共享项目时，原来的邀请仍然有效，离线编辑也会同步。如果端口被其他程序占用，Moss 会生成新邀请，请把它发给其他人。把项目从 Mac 搬到服务器以后，旧邀请就不能用了。

在**要停止共享吗？**和**要离开共享项目吗？**对话框中，可以等待 Moss 检查和上传剩余文件。每有文件处理完毕，剩余数量就会更新。所有文件处理完毕后，提示会消失。如果检查或上传失败，可以点**取消**，回到**共享**查看错误。如果文件还没传到就断开连接，其他人将听不到仍需从你的副本获取文件的片段。要发送剩余文件，可以再次共享项目，或在同一台服务器上重新打开项目。

连上以后，**共享**对话框会显示你的 Mac 和服务器之间是不是直连。Moss 会自动尝试直连。如果网络不允许，数据会全部从入口走，大的录音文件会慢一些。

## 其他

- **空间：** 服务器最多用 50 GB，每个项目最多 10 GB，并且始终给硬盘留出 5 GB。文件会把空间的最后一部分留给编辑，每个项目最多 200 MB。所以项目放不下新的录音时，大家仍然可以一起编辑。
- **如果有一项修改谁都读不懂，** 所有人的 Moss 都会停在同一个地方，提示有更改已损坏，或者提示有人用了其实并不存在的更新版本。现在的服务器会拒绝这种修改，但旧的服务器可能已经存下了一项。先用下面**要卸载服务器**里的第一条命令停止服务器，再看[怎样让历史在它之前结束](sharing-server-linux.md#如果有一项修改谁都读不懂)。在这里，程序是 `/Applications/Moss.app/Contents/MacOS/moss-server`，文件夹是 `~/moss-server/data`。要重新启动服务器，请运行[在 Mac 上启动服务器](#在-mac-上启动服务器)里的最后一条命令，也就是带 `launchctl bootstrap` 的那条。
- **备份：** 请备份项目和密钥。各自的副本可能缺少尚未同步的修改或录音。不要把旧的 `~/moss-server/data` 放回去用，从备份恢复整台 Mac 以后也一样：如果本机已经收到的修改比服务器上的多，服务器会拒绝连接。否则修改历史也可能分叉，Moss 也可能没有发现服务器丢失的录音。

  正确的做法是找出内容最全的那份副本，选**文件 → 保存为…**，把新项目重新共享，再发一个新邀请。

  唯一的例外是项目文件夹里的 `key` 文件，因为它从不改变。如果 Moss 提示某个项目的密钥已损坏，或者所有人的邀请突然都失效了，就只把备份里的这一个文件拷贝到原来的文件夹，再点**重试**。`~/moss-server/log.txt` 里带 `refused` 的那一行，开头就是文件夹名的前 8 个字符。
- **日志也会记录磁盘问题：** 如果服务器因无法读取或写入文件而传输失败，带 `refused` 的那一行会写明原因。所有人都保持连接，Moss 会自动重试传输。如果服务器没有权限打开项目，Moss 会请成员让服务器的所有者检查权限。如果服务器在统计磁盘用量时无法读取项目文件夹，日志里带 `cannot be read` 的那一行以文件夹名的前 8 个字符开头。改好权限后，在**共享**中点**重试**，或者再次加入。服务器可以继续运行。服务器崩溃以后，日志里可能出现 `put 40 bytes of an unfinished change into changes.damaged-1`。通常什么都没有丢：服务器还没有向任何人确认过这项修改，Moss 会重新发送。如果服务器没有崩溃过，可能是磁盘损坏了已经确认的修改，请按上面的办法，把内容最全的那份副本作为新项目重新共享。
- **隐私：** 项目和密钥都在 `~/moss-server` 里，没有加密。为了建立直连，服务器和每台 Mac 会定期向 [iroh](https://www.iroh.computer) 的公共服务器查询自己的公网地址。对方能看到这个地址和查询时间，看不到项目、密钥和邀请。
- **通话：** 服务器只转发大家说的话，不保存。线路上是加密的，但服务器自己能看到内容，所以管服务器的人有办法听到。
- **更新 Moss 以后，** 要重新启动服务器，不然它还在运行旧版本，Moss 可能会提示服务器太旧，不能通话。服务器在 Linux 上时，请看 [Linux 教程](sharing-server-linux.md)。在自己的 Mac 上运行：

  ```sh
  launchctl kickstart -k gui/$(id -u)/com.miaoyinmusic.moss-server
  ```

- **不想再让别人连进来，** 就关掉入口。用 Tailscale 的：

  ```sh
  /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --tls-terminated-tcp=8443 off
  ```

  用自己域名的：运行 `brew services stop caddy`，再删掉路由器里的端口转发。

  然后用上面的命令重新启动一次服务器。不重启的话，已经直连的人不会断开。
- **要卸载服务器，** 先关掉入口，再粘贴下面的命令。项目仍然留在 `~/moss-server`。

  ```sh
  launchctl bootout gui/$(id -u)/com.miaoyinmusic.moss-server
  rm ~/Library/LaunchAgents/com.miaoyinmusic.moss-server.plist
  ```
