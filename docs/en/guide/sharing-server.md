# Set up a sharing server

[中文](../../zh/guide/sharing-server.md)

A sharing server keeps a copy of each project you share so you can work on it together from different computers. You need one server. Your collaborators need only Moss.

You do not need a separate computer. Moss includes the server from version 0.2.6 onward. You can run it on your own Mac.

| The server runs on | Others reach it through | Choose this if |
|---|---|---|
| Your Mac | [Tailscale](#use-tailscale) | You want the easiest way, without changing your router settings. |
| Your Mac | [Your own domain (DDNS) and port forwarding](#use-your-own-domain-ddns) | You have a public IP address and do not want to use Tailscale. |
| A Linux computer that is always on | Tailscale | You want others to sync while your Mac is off. See the [Linux guide](sharing-server-linux.md). |

If the server runs on your Mac, others can connect only while the Mac is on, awake and logged in. While the server is offline, everyone can keep editing their own copy. Moss syncs changes automatically when the server comes back online.

## Start the server on your Mac

Moss must be in the Applications folder. Open **Terminal**. Paste each of these blocks and press Return.

Make a folder for the server and a secret key.

```sh
mkdir -p ~/moss-server ~/Library/LaunchAgents
chmod 700 ~/moss-server
test -e ~/moss-server/key || (umask 077; openssl rand -hex 32 > ~/moss-server/key)
```

Set the server to start when you log in to macOS.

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

Check that the server is running.

```sh
/Applications/Moss.app/Contents/MacOS/moss-server --check 127.0.0.1:18795
```

Look for `Moss sharing server ready at 127.0.0.1:18795.` If it does not, wait 10 seconds and try again. If that does not help, check `~/moss-server/log.txt`.

Keep the Mac awake.

- On a desktop Mac, open **System Settings → Energy** and turn on **Prevent automatic sleeping when the display is off**.
- On a laptop, connect the power adapter, open **System Settings → Battery → Options** and turn on **Prevent automatic sleeping on power adapter when the display is off**. Leave the lid open.

macOS may tell you that a background item was added. That is the server.

At this point only your Mac can reach the server. Choose **one** of the following ways to let others connect.

## Use Tailscale

[Tailscale](https://tailscale.com) gives your Mac a public name with a certificate. This part of Tailscale is called Funnel. Only you need a Tailscale account. Tailscale has a free plan for personal use.

1. [Install Tailscale](https://tailscale.com/download) from its website and log in.
2. Paste this into Terminal.

   ```sh
   /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795
   ```

   On first use, Tailscale shows a link. Open it, allow Funnel, and paste the command again if it has stopped.
3. Look up the name of your Mac.

   ```sh
   /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel status
   ```

   Your server address is this name with the port. It looks like `<machine>.<tailnet>.ts.net:8443`.
4. Open the [list of machines](https://login.tailscale.com/admin/machines) and choose **Disable Key Expiry** in the menu of this Mac. Otherwise others lose access after about 180 days.

Allow up to 10 minutes for a new name to work everywhere. Then [check from outside your network](#check-it-from-outside).

## Use your own domain (DDNS)

You need a domain name that always points to your home network, and one open port on your router.

1. **Check your public address.** Compare the WAN or internet address in your router with the address on a “what is my IP” page. If they are different, or if the router shows an address that starts with `10.`, `192.168.`, `172.16.` to `172.31.` or `100.64.` to `100.127.`, your provider does not give you a public address. Use Tailscale instead. Some providers also block port 443 on home connections, for example in mainland China. If [the check from outside your network](#check-it-from-outside) fails for that reason, use Tailscale, too.
2. **Set up a domain.** Use a dynamic DNS service, or the one in your router. It must update the name when your address changes. The examples below use `studio.moss.test`.
3. **Open the port.** In your router, give your Mac a fixed local address. Forward TCP port `443` to port `443` on your Mac. Do not forward `18795`. That port has no encryption.
4. **Install Caddy.** It gets a certificate and renews it. If you use Caddy already, add the three lines from `studio.moss.test {` to `}` to your own Caddyfile, and run only the last command. Otherwise install [Homebrew](https://brew.sh) and replace the example domain with yours before you paste these commands.

   ```sh
   brew install caddy
   cat > "$(brew --prefix)/etc/Caddyfile" <<EOF
   studio.moss.test {
       reverse_proxy 127.0.0.1:18795
   }
   EOF
   brew services restart caddy
   ```

   If macOS asks whether Caddy may accept incoming connections, allow it.

Your server address is the name with the port, for example `studio.moss.test:443`.

Some routers do not let a Mac at home reach its own public name. If the server works from outside but not on the Mac where it runs, replace the example domain and run this on that Mac.

```sh
echo "127.0.0.1 studio.moss.test" | sudo tee -a /etc/hosts
```

With Caddy, everybody needs Moss 0.2.3 or newer.

## Check it from outside

Turn off Wi-Fi and Tailscale on your phone. Replace `studio.moss.test:8443` with your server name and port, then open this URL in the phone’s browser.

```
https://studio.moss.test:8443/.well-known/moss
```

The page must show `{"moss":1}`.

## Add the server in Moss

1. In Moss, open **Settings → Sharing** and click **Add Server…**. Enter the server address.
2. Copy the key in Terminal.

   ```sh
   pbcopy < ~/moss-server/key
   ```

3. In Moss, click **Paste** next to **Key**. Then click **Check & Add**. Make sure **Share projects through** shows this server.
4. Go back to your project, click **Share** at the top right, and click **Share** in the dialog.

If this copy of Moss hosts the project locally, choose a server, click **Share Through Server…**, then click **Share Through Server** to confirm. Moss moves the project to the server and creates a new invitation.

A project you stopped sharing may briefly be shared from this Mac while Moss catches up before moving it. Sharing stays stopped if the move fails or you close the project before the new server accepts it.

If you do this right after opening the project, or again right after a move that failed, Moss waits up to 6 seconds so that the others can connect again and send what they did meanwhile. If someone who is connected has made an edit that does not fit together with someone else’s, their Moss first has to take it back or make it again. That can take until they stop recording, and Moss waits up to 10 seconds for it. If they are still recording then, the project stays on this Mac. Try again when they stop. Anything that has not arrived when the project moves, such as an unfinished recording, stays only in that person’s copy.

## Invite others

- To invite someone to **one project**, click **Share**, then **Copy**, and send the invitation. The other person opens Moss, chooses **Join** and pastes it.
- To invite someone to **the whole server**, open **Settings → Sharing** and click **Copy Link** next to the server. Anyone with this link can open the listed projects and share new ones on your server. Send it only to people you trust.

**An invitation to a project on a separate server keeps working** as long as the project is on that server. **Leave…** ends only the connection of your own copy, and **Move to Trash…** moves only your copy. Anyone who has the invitation can still open and edit the project on the server. Moss cannot withdraw an invitation. To go on without those who have it, choose **File → Save As…** and share the new project, which gets an invitation of its own.

**When you share a project from your own Mac** without a server, only other windows and users on this Mac can join. Only projects you have open and shared can be joined. **Stop Sharing…** disconnects the other windows. They can keep working in their own copies. When you share the project here again, the same invitation works and offline edits sync. If another program has taken the port, Moss gives you a new invitation to send. Once you move a project from your Mac to a server, its old invitation no longer works.

In **Stop Sharing?** and **Leave Shared Project?**, you can wait while Moss checks and uploads the remaining files. The count updates as files finish. When all files are ready, the warning goes away. If a check or upload fails, use **Cancel** to see the error in **Share**. If you disconnect before the files arrive, others won’t hear regions that still need files from your copy. To send the remaining files, share the project again or reopen it on the same server.

Once you connect, the **Share** dialog says whether your Mac has a direct connection to the server. Moss tries to establish a direct connection automatically. If the networks do not allow it, all data goes through the public entry point. Large recordings can take longer to transfer.

## Good to know

- The server limits **storage** to 50 GB in total and 10 GB per project. It reserves 5 GB of free disk space. Files leave the last part of the space to edits, up to 200 MB per project. So when a project has no room for another recording, you can still edit it together.
- **If nobody can read a change,** everybody’s Moss stops at the same place and names a damaged change or a newer version of Moss that does not exist. This server refuses such changes, but an older one may have stored one. Stop the server with the first command under **To remove the server** below. Then see [how to end the history before it](sharing-server-linux.md#if-nobody-can-read-a-change). The program is `/Applications/Moss.app/Contents/MacOS/moss-server` here, and the folder is `~/moss-server/data`. To start the server again, run the last command under [Start the server on your Mac](#start-the-server-on-your-mac), the one with `launchctl bootstrap`.
- **Back up the projects and key.** Local copies may lack changes or recordings that have yet to sync. Never put an old copy of `~/moss-server/data` back, even after restoring the whole Mac. If a Mac has already received more changes than the server holds, the server refuses the connection. Otherwise histories can still diverge, and Moss may fail to detect missing recordings. Find the most complete copy, choose **File → Save As…**, share the new project and send a new invitation.

  The only exception is the file `key` in a project’s folder, because it never changes. If Moss says that a project’s key is damaged, or if suddenly nobody’s invitation is valid any more, copy only this file from the backup into the same folder. Then click **Try Again**. In `~/moss-server/log.txt`, the line with `refused` begins with the first eight characters of the folder’s name.
- **The log also tells you about the disk.** If a file transfer fails because the server cannot read or write the file, a line with `refused` says why. Everyone stays connected, and Moss retries the transfer. If the server lacks permission to open a project, Moss tells people to ask the server’s owner to check its permissions. If the server cannot read the project folder when counting disk usage, a line with `cannot be read` begins with the first eight characters of the folder’s name. Once the owner fixes the permissions, click **Try Again** in **Share** or join again. The server can stay running. After a crash, a line can say `put 40 bytes of an unfinished change into changes.damaged-1`. Normally nothing is lost: the server had not confirmed this change to anyone, and Moss sends it again. If the server had not crashed, the disk may have damaged confirmed changes. Then share the most complete copy as a new project, as described above.
- Moss stores **projects and the key** without encryption in `~/moss-server`. To find a direct connection, the server and each Mac regularly ask public servers of [iroh](https://www.iroh.computer) for their own internet address. Those servers see that address and the time, but no projects, keys or invitations.
- The server forwards **calls** without recording them. Audio travels over encrypted connections. The server can read the audio, so its operator could listen.
- **After a Moss update,** start the server again. Until then it runs the old version, and Moss may say that it is too old for calls. For a server on Linux, see the [Linux guide](sharing-server-linux.md). On your Mac, run this command.

  ```sh
  launchctl kickstart -k gui/$(id -u)/com.miaoyinmusic.moss-server
  ```

- **To stop others from reaching the server,** close the public entry point. For Tailscale, run this command.

  ```sh
  /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --tls-terminated-tcp=8443 off
  ```

  If you use your own domain, run `brew services stop caddy` and remove the port forwarding rule from your router.

  Then start the server again with the command above. Otherwise those who have a direct connection stay connected.
- **To remove the server,** close the public entry point first. Then paste this. Your projects stay in `~/moss-server`.

  ```sh
  launchctl bootout gui/$(id -u)/com.miaoyinmusic.moss-server
  rm ~/Library/LaunchAgents/com.miaoyinmusic.moss-server.plist
  ```
