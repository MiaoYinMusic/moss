# Set up a sharing server

[中文](sharing-server.zh-CN.md)

A sharing server lets people on other computers work on your projects with you. It keeps a copy of every project that you share. You need only one server. The others need only Moss.

You do not need a separate computer. The server program is a part of Moss 0.2.6 and newer, so it can run on your own Mac.

| The server runs on | Others reach it through | Choose this if |
|---|---|---|
| Your Mac | [Tailscale](#2a-use-tailscale) | You want the easiest way. You change nothing on your router. |
| Your Mac | [Your own name (DDNS) and a port of your router](#2b-use-your-own-name-ddns) | You have a public IP address and do not want to use Tailscale. |
| A Linux computer that is always on | Tailscale | You want others to work while your Mac is off. See the [Linux guide](relay.md), which is in Chinese. |

If the server runs on your Mac, others can connect only while the Mac is on, awake and logged in. At other times they can go on with their own copies. Moss exchanges the changes when the server is back.

## 1. Start the server on your Mac

Moss must be in the Applications folder. Open **Terminal**. Paste each of these blocks and press Return.

Make a folder for the server and a secret key:

```sh
mkdir -p ~/moss-server ~/Library/LaunchAgents
chmod 700 ~/moss-server
test -e ~/moss-server/key || (umask 077; openssl rand -hex 32 > ~/moss-server/key)
```

Tell macOS to start the server when you log in:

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

Check it:

```sh
/Applications/Moss.app/Contents/MacOS/moss-server --check 127.0.0.1:18795
```

It must say `Moss sharing server ready at 127.0.0.1:18795.` If it does not, wait 10 seconds and try again. If that does not help, look into `~/moss-server/log.txt`.

Keep the Mac awake:

- On a desktop Mac, open **System Settings → Energy** and turn on **Prevent automatic sleeping when the display is off**.
- On a laptop, connect the power adapter, open **System Settings → Battery → Options** and turn on **Prevent automatic sleeping on power adapter when the display is off**. Leave the lid open.

macOS may tell you that a background item was added. That is the server.

At this point only your Mac can reach the server. Now choose **one** way for the others.

## 2a. Use Tailscale

[Tailscale](https://tailscale.com) gives your Mac a public name with a certificate. This part of Tailscale is called Funnel. Only you need a Tailscale account. Tailscale has a free plan for personal use.

1. [Install Tailscale](https://tailscale.com/download) from its website and log in.
2. Paste this into Terminal:

   ```sh
   /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795
   ```

   The first time, Tailscale shows a link. Open it, allow Funnel, and paste the command again if it has stopped.
3. Look up the name of your Mac:

   ```sh
   /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel status
   ```

   Your server address is this name with the port, for example `my-mac.tail1234.ts.net:8443`.
4. Open the [list of machines](https://login.tailscale.com/admin/machines) and choose **Disable Key Expiry** in the menu of this Mac. Otherwise the server stops being reachable after about 180 days.

A new name can take up to 10 minutes to work everywhere. Continue with [step 3](#3-check-it-from-outside).

## 2b. Use your own name (DDNS)

You need a name that always leads to your home, and one open port on your router.

1. **Check your public address.** Compare the WAN or internet address in your router with the address on a “what is my IP” page. If they are different, or if the router shows an address that starts with `10.`, `192.168.`, `172.16.` to `172.31.` or `100.64.` to `100.127.`, your provider does not give you a public address. Use Tailscale instead. Some providers also block port 443 on home connections, for example in mainland China. If [step 3](#3-check-it-from-outside) fails for that reason, use Tailscale, too.
2. **Get a name.** Use a dynamic DNS service, or the one in your router. It must update the name when your address changes. The examples below use `moss.example.com`.
3. **Open the port.** In your router, give your Mac a fixed local address. Then forward TCP port `443` to port `443` of your Mac. Do not forward `18795`. That port has no encryption.
4. **Install Caddy.** It gets a certificate and renews it. If you use Caddy already, add the three lines from `moss.example.com {` to `}` to your own Caddyfile, and run only the last command. Otherwise get [Homebrew](https://brew.sh), and paste this with your own name:

   ```sh
   brew install caddy
   cat > "$(brew --prefix)/etc/Caddyfile" <<EOF
   moss.example.com {
       reverse_proxy 127.0.0.1:18795
   }
   EOF
   brew services restart caddy
   ```

   If macOS asks whether Caddy may accept incoming connections, allow it.

Your server address is the name with the port, for example `moss.example.com:443`.

Some routers do not let a Mac at home reach its own public name. If the server works from outside but not on the Mac where it runs, paste this there:

```sh
echo "127.0.0.1 moss.example.com" | sudo tee -a /etc/hosts
```

With Caddy, everybody needs Moss 0.2.3 or newer.

## 3. Check it from outside

Turn off Wi-Fi and Tailscale on your phone. Then open this address in its browser, with your own server address:

```
https://my-mac.tail1234.ts.net:8443/.well-known/moss
```

The page must show `{"moss":1}`.

## 4. Add the server in Moss

1. In Moss, open **Settings → Sharing** and click **Add Server…**. Enter the server address.
2. Copy the key in Terminal:

   ```sh
   pbcopy < ~/moss-server/key
   ```

3. In Moss, click **Paste** next to **Key**. Then click **Check & Add**.
4. Go back to your project, click **Share** at the top right, and click **Share** in the dialog.

If you have already shared the project on this Mac, the dialog has **Share Through Server…** instead. The project moves to the server and gets a new invitation.

## 5. Invite others

- **To one project:** click **Share**, then **Copy**, and send the invitation. The other person opens Moss, chooses **Join** and pastes it.
- **To the whole server:** in **Settings → Sharing**, click **Copy Link** next to the server. Anyone with this link can open the listed projects and share new ones on your server. Send it only to people you trust.

After the connection, the **Share** dialog says whether your Mac has a direct connection to the server. Moss tries this by itself. If the networks do not allow it, all data goes through the entrance. Then large recordings take longer.

## Good to know

- **Space:** the server uses up to 50 GB, up to 10 GB for each project, and leaves 5 GB of your disk free.
- **Backup:** everybody who works on a project has a complete copy, so you need no backup of the server. Do not put an old copy of `~/moss-server/data` back, also not after you have restored your Mac from a backup: the others have newer changes, and Moss refuses to connect. Instead, take the copy that has the most in it, choose **File → Save As**, share the new project and send a new invitation.
- **Privacy:** the projects and the key are in `~/moss-server`. They are not encrypted there. To find a direct connection, the server and each Mac regularly ask public servers of [iroh](https://www.iroh.computer) for their own internet address. Those servers see that address and the time, but no projects, keys or invitations.
- **Calls:** the server passes on what people say and stores none of it. The connections are encrypted, but the server itself can read what it passes on. So whoever runs it could listen.
- **After a Moss update,** start the server again. Until then it runs the old version, and Moss may say that it is too old for calls. For a server on Linux, see the [Linux guide](relay.md). On your Mac:

  ```sh
  launchctl kickstart -k gui/$(id -u)/com.miaoyinmusic.moss-server
  ```

- **To stop others from reaching the server,** turn off the entrance. With Tailscale:

  ```sh
  /Applications/Tailscale.app/Contents/MacOS/Tailscale funnel --tls-terminated-tcp=8443 off
  ```

  With your own name: `brew services stop caddy`, and remove the port from your router.

  Then start the server again with the command above. Otherwise those who have a direct connection stay connected.
- **To remove the server,** turn off the entrance first. Then paste this. Your projects stay in `~/moss-server`.

  ```sh
  launchctl bootout gui/$(id -u)/com.miaoyinmusic.moss-server
  rm ~/Library/LaunchAgents/com.miaoyinmusic.moss-server.plist
  ```
