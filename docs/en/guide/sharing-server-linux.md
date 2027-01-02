# Share Moss projects on your own Linux machine

[中文](../../zh/guide/sharing-server-linux.md)

Use this guide to keep a sharing server running on Linux. Tailscale Funnel forwards connections to the local Moss service.

If you have no Linux machine, you can [set up a sharing server](sharing-server.md) on your Mac.

Run `moss-server` on an Ubuntu machine that stays on. Once your project finishes syncing, you can quit Moss on your Mac. Your collaborator can still open the project with an invitation and upload changes. They need a compatible version of Moss. They can join without installing Tailscale or joining your tailnet.

Each Mac first finds the server through its public entry point. After checking the invitation or server key, Moss tries to reach the server directly over encrypted UDP. If it succeeds, edits and recordings bypass the entry point. If either network blocks direct connections, Moss relays data through the entry point. The invitation and steps stay the same. You need no new router ports or firewall changes.

Here, Tailscale Funnel forwards port 8443 to `127.0.0.1:18795`. You can also use your own HTTPS or TLS entry point. Terminate TLS on the server and forward traffic to that port.

Preserve the authorization header and allow WebSocket upgrades. For older versions of Moss and the command-line check below, also forward the raw TCP stream unchanged after TLS decryption. The command-line check rejects port 443, so give your entry point another port or use the check in Moss. Never log authorization headers or request bodies.

Check that the server supports `--direct`, `--key-file`, `--project-gb`, `--project-changes` and `--check`. Both Macs need a version of Moss that accepts `moss+tls://` invitations and warns when a project runs out of space.

The installer rejects builds that lack the direct connection, key file or protocol check options. It also checks that the usage text mentions Landlock and seccomp isolation.

## Reserve the port and allow Funnel

Run the commands below from the repository root on your Mac. Replace `<ssh-host>` with your SSH alias and `<machine>.<tailnet>.ts.net` with the full machine name from Tailscale. Keep the quotes.

- Use Ubuntu 24.04 x86_64 on the server and sign in to Tailscale. The SSH user needs access to Docker, `systemctl --user` and Funnel. Install Python 3, `ss`, `timeout`, `openssl` and `tar`. The host needs no Rust installation.
- On the Mac, use the Rust toolchain the repository specifies. You need the dependencies in your local Cargo cache, Python 3 and OpenSSL 3 or 4. On Apple silicon the check script prefers Homebrew’s OpenSSL 3.
- Ask your tailnet administrator to give the machine the `funnel` node attribute in the policy file. For a tagged machine, target its tag. Alternatively, send the administrator the approval link the command prints on first use. Run the install command again after approval.

The installer changes Tailscale settings as the SSH user. If Funnel reports `Access denied: serve config denied`, ask the machine administrator to run this command once for that account. Then rerun the installer. That user can now change Tailscale settings on the machine without sudo.

```sh
ssh -t '<ssh-host>' 'sudo tailscale set --operator="$(id -un)"'
```

Check existing entry points. **Reserve 8443 for Moss alone.** Stop here if anything else uses it. The installer can automatically turn off only a rule it created on 8443.

```sh
ssh '<ssh-host>' 'tailscale funnel status'
```

**Do not use 443.** Many machines already host tailnet-only services there. Enabling Funnel on that port exposes them all to the public. These commands change only 8443.

## Build and install

```sh
scripts/relay/build-linux.sh '<ssh-host>'
ssh '<ssh-host>' 'loginctl enable-linger "$(id -un)"'
scripts/relay/install.sh '<ssh-host>' --funnel
```

The build script packages only `crates/sharing`, `crates/sharing-network`, a minimal workspace, toolchain settings and the cache of locked dependencies. On the first run, the server may need to pull the matching official Rust Docker image.

For compatibility with Snap installations of Docker, the script creates a temporary workspace under `~/moss-relay/build.XXXXXXXX` on the server and cleans it up afterward. The container builds offline with the SSH user’s UID and GID. The executable goes in `~/moss-relay/bin/moss-server`.

If the script reports missing cache entries, try again on a Mac with a complete dependency cache.

`moss-server` reads the key for creating projects with `--key-file <file>`. By default, the service limits the data directory to 50 GB (`--max-gb`) and each project to 10 GB (`--project-gb`). It reserves 5 GB of free disk space (`--reserve-gb`).

Files leave the last part of each limit to edits: a twentieth, but at most 200 MB per project and 1 GB for the whole server. So people can still edit together when there is no room for another recording.

Each project can store 1,000,000 changes by default (`--project-changes <n>`). To change a limit, append the option and an integer, such as `--project-gb 15`, to the `ExecStart` line in `scripts/relay/moss-relay.service`. Run the installer again.

By default, each project accepts 8 simultaneous connections (`--project-connections <n>`) and the server accepts 32 in all. Voice calls count separately with the same limits of 8 per project and 32 per server.

Everyone can still join a call when the project is full. The service setting `TasksMax=288` includes these calls. If you replace only the executable and skip the service update, the old `TasksMax=224` stays in effect. New connections may fail when many people join.

The installer enables `--direct` by default. At startup the server asks several public iroh servers for its public address over UDP. Each Mac does the same when it first receives direct connection details. Each side keeps at most one lookup connection over IPv4 and one over IPv6. It sends a keepalive every 25 seconds when idle.

About every five minutes, or after a major network change, each side repeats the lookup and replaces its connections. The server keeps checking even with nobody online. A Mac may keep checking after you close the project until you quit Moss.

The public servers see the public IP address, port, connection time and QUIC connection ID. Lookups omit the Moss public keys of both machines, invitations, server keys and relay tokens. Neither side connects to iroh’s public relays. When a relay is necessary, edits and recordings pass only through your own entry point and relay.

- To stop server lookups, append `--direct-lookup none` to `ExecStart` and reinstall. Direct connections may still work on a LAN. Connections across networks may need a relay. Use `--direct-lookup iroh` to restore the default.
- This option affects only the server. To return connecting Macs to the old behavior too, remove `--direct` and `--direct-lookup` and its value from the service configuration. Run the installer again, then restart Moss on both Macs. All shared data now goes through the entry point. Macs still perform lookups for other servers that support direct connections.

The installer creates `~/moss-relay/data` and an owner-only key file at `~/moss-relay/key`. It keeps any existing key and enables the systemd user service. It checks which process listens on `127.0.0.1:18795` and verifies that all other TCP listeners for the service use loopback only. It runs `~/moss-relay/bin/moss-server --check 127.0.0.1:18795` on the server and waits for startup and a valid protocol reply.

On each startup or rollback, the installer allows 30 seconds total to find the service process, verify listeners and check the protocol. A probe that times out gets one more second to exit before the script kills it. With `--funnel`, the installer runs these commands after the checks and shows the status. You can skip running them yourself.

```sh
tailscale funnel --bg --tls-terminated-tcp=8443 tcp://127.0.0.1:18795
tailscale funnel status --json
```

The installer checks 8443 before starting or stopping the service. After enabling Funnel it verifies the TLS hostname, public hostname and forwarding target. It writes one line to `~/moss-relay/funnel`, in the form `<machine>.<tailnet>.ts.net:8443 tcp://127.0.0.1:18795`.

Keep this file. An empty file from an earlier version cannot prove who owns the rule. If you find one during an upgrade, verify and disable your rule manually. Check that 8443 is free, then install with `--funnel`.

Omit `--funnel` to avoid creating a new public entry point. When updating an existing public service, with or without that flag, the script backs up the running executable and service configuration. It turns off its rule and confirms removal before restarting. If the new build fails to start or pass the checks, the script tries to restore the old build.

Before restoring forwarding, the installer requires the old build to pass the same listener and protocol checks and mention Landlock and seccomp isolation in its usage text. If only that statement is missing, the old build runs on loopback alone and Funnel stays off.

If the old build lacks `--check` or still fails the checks, 8443 stays closed. Check the service log, fix the problem and reinstall with `--funnel`.

Run `loginctl enable-linger` before installing so the service survives SSH logout and starts at boot. When creating or updating a public service, the script checks that `Linger` is `yes` for the user before removing an existing rule and restarting.

If linger is off or the query times out, the script keeps the existing service and rule. If you lack permission, ask the machine administrator to enable linger for your login account. Reinstall with `--funnel`.

## Check from your Mac and share

```sh
scripts/relay/check.sh '<machine>.<tailnet>.ts.net:8443'
```

First check that the certificate is trusted and matches the machine name. Then look for a reply from Moss. The script sends a protocol 2 `CHECK_SERVER` probe and accepts only `Checked`. In Moss, **Check** and **Check & Add** check permission to create projects (`CHECK_KEY`) when you supply a key. Without a key they check the server (`CHECK_SERVER`). Newer entry points can answer directly. Older servers need the corresponding protocol probe.

The script creates no project. It cannot verify the key or measure sync speed. If the certificate check fails, check the name, port and Funnel status. If the certificate passes but Moss stays silent, check the forwarding target and service log.

```sh
ssh '<ssh-host>' 'tailscale funnel status'
ssh '<ssh-host>' 'systemctl --user status moss-relay.service'
ssh '<ssh-host>' 'journalctl --user -u moss-relay.service -n 50 --no-pager'
```

Stop screen recording and make sure nobody can see your screen before reading the key separately.

```sh
ssh '<ssh-host>' 'cat ~/moss-relay/key; echo'
```

1. In Moss, open **Settings → Sharing** and click **Add Server…**.
2. Enter `<machine>.<tailnet>.ts.net:8443` without a protocol prefix and the 64-digit hexadecimal key you just read. Click **Check & Add**. Moss normally selects the first server under **Share projects through**. If the previous choice failed to save, select the server again. You can add up to 16 servers.
3. Open a small project and click **Share**. Select **Show in the server's session list** to let everyone who joins the server see and open the project. Clear it to require an invitation to join. Click **Share** to confirm. You can change this later.
4. Choose how your collaborator joins.
   - **Join the server.** In **Settings → Sharing**, click **Copy Link** for the server and send the link privately. It looks like `moss+server://<machine>.<tailnet>.ts.net:8443/<key>` and contains the server key. Your collaborator pastes it once on the **Join** page of the start window. They can then see listed projects and who’s online, double-click to open a project and share new projects on this server.
   - **Join one project.** Wait for changes and recordings to upload and the invitation to appear. Click **Copy** in **Share** and send the invitation in the form `moss+tls://<machine>.<tailnet>.ts.net:8443/<project>/<secret>`. Your collaborator pastes it on the **Join** page, clicks **Continue**, names the local copy and clicks **Join**.
5. Wait for all audio to upload. Quit Moss and check that your collaborator can reopen the project.

Once connected, open **Share** to see the route. Look for **Direct connection to the server.** or **Through the server’s entrance. Large files can take longer.**

Previously shared projects stay off the list until you select the checkbox in **Share**. Moss 0.2.2 can join by invitation but does not recognize server links or lists.

Moss records uploads, downloads and failed uploads in local settings by project and server. When you reopen the project or click **Try Again**, Moss sends new files first and checks older ones in the background. It also checks the local media folder while connecting, offline or after a refused connection.

If a check fails, Moss explains why and retries. Before closing the project, wait for recordings to finish writing and imports to complete. Check that no files are waiting to upload.

If the server rejects a file or Moss skips a hard link or symbolic link, **Share** shows the filename and reason. Once the other files and edits go through, you can still copy the invitation. Your collaborator may miss those recordings. Follow the message to free space or replace links with regular files, then reopen the project.

When the project or the whole server reaches its connection limit, Moss says that the project has too many open connections and retries automatically at increasing intervals up to 5 seconds. It does the same when a call fills up. Project sync continues during call retries. If a project already has an invitation and goes offline or the server refuses the connection, you can click **Try Again** in **Share**. Moss stops automatic retries for an invalid invitation or creation key.

Moss gives separate warnings for space and change limits. In either case, it keeps downloading existing changes and recordings. New edits stay local until the problem clears. Moss then sends them in order.

- `This project has reached its space on the sharing server. Ask the server's owner.` Increase `--project-gb`.

  If space remains, check the limit of 20,000 media files per project. Partial uploads count.
- `The sharing server is full. Ask its owner to make room.` Free disk space or increase `--max-gb` as needed.
- `This project has reached its change limit on the sharing server. Ask the server’s owner to raise it.` The project has reached its maximum number of changes.

  Increase `--project-changes`, for example to `--project-changes 2000000`. Freeing disk space cannot raise this limit.

After changing limits, rerun the installer to restart the service. Update the server and Moss on both Macs together.

If the server finds damage in a project’s history or key, it refuses everyone who needs the damaged part, and Moss stops until you click **Try Again**.

- `The server is missing part of this project’s history. …` The history on the server is damaged or incomplete. Follow [these steps](#if-the-server-loses-data).
- `The key of this project on the sharing server is damaged. Ask the server's owner to restore it from a backup.` Copy only the file `key` from a backup into the project’s folder in `~/moss-relay/data`, then click **Try Again**. A project’s key never changes, so an old copy is safe. Never restore the whole folder.

  The server notices this only if the file has the wrong length. Otherwise everyone suddenly reads `This invitation is not valid, or not any more. Ask for a new one.` A new invitation does not help then, but the old key does.

The service log says why the server refuses someone or loses a connection because of its disk, for example `1a2b3c4d refused: Permission denied (os error 13) (0 similar refusals omitted)`. The first eight characters are the beginning of the project’s folder name. The line contains no names, addresses or invitations. Each reason appears at most once a minute, but every damaged project gets its own line. `All connections of this server are in use.` means the whole server has reached its limit, not one project.

The log has such a line, too, when a file transfer fails because the server cannot read the file, or cannot write it although there is space. Everyone stays connected, and Moss retries the transfer.

If the server lacks permission to open a project, for example after a copy with `sudo`, Moss tells people to ask the server’s owner to check its permissions. Fix the ownership and permissions of the project folder and its files. People can then click **Try Again** in **Share** or join again while the server stays running. If the server cannot read the project folder when counting disk usage, the log says `1a2b3c4d cannot be read, so its space cannot be counted: Permission denied (os error 13)`. The space counts again within about a minute of fixing the permissions. If the server started in the meantime, it can let this project exceed `--project-gb` until then, and all projects together `--max-gb`, at most by the size of the folders that it could not read. `--reserve-gb` still applies.

After a crash or a power failure, the log can say `1a2b3c4d put 40 bytes of an unfinished change into changes.damaged-1` when someone opens the project. Normally nothing is lost: the server had not confirmed this change to anyone, and Moss sends it again. If the server had not crashed, its disk may have damaged confirmed changes. Then follow [these steps](#if-the-server-loses-data).

The first time you open a project folder from someone else, Moss asks before connecting if the folder contains a remote invitation. Choose **Stay Offline** to work offline and confirm later in **Share**. Moss saves your choice locally by project ID and server address.

Moss resumes unfinished imports only from local settings. It ignores an old `unfinished/imports.txt` in the project and warns you once. Reimport any files you still need.

**Remove** in settings forgets the server on this Mac alone. Existing shares keep their servers. If Moss cannot save your choice of server or **This Mac only**, it disables new shares until it can save the setting.

Funnel’s bandwidth limit applies only to traffic it relays. Tailscale publishes no figure. A December 2026 test measured about 25 Mbit/s across all connections combined, well below the speed of either network.

Moss records 32-bit floating-point audio. Three minutes of stereo at 48 kHz takes about 69 MB and transfers in about 22 seconds at that speed. Simultaneous transfers share the bandwidth. Edits still arrived in about 0.06 seconds. Direct connections bypass this limit. On the same day, a direct LAN connection took about 3 seconds to upload 100 MB and 1.5 seconds to download it. Edits arrived in about 6 milliseconds.

Direct speed across networks depends on both connections. If **Share** always shows the entry point, the networks may block direct connections. Consider Tailscale node sharing. Your collaborator needs a free Tailscale account and can access the shared machine without joining your tailnet.

## Data and permissions

With `--direct`, one systemd service runs two `moss-server` processes. One stores projects and the other handles connections. If either exits, the other exits too. systemd restarts both.

- Use Linux kernel 6.2 or later with Landlock (ABI 3 or later) and seccomp enabled. The service refuses to start if any required restriction fails.
- The main process reads the server key, binds the entry point and a system-assigned loopback port, starts the child process and then isolates itself. It accepts requests on the loopback port, checks invitations and keys, reads and writes `~/moss-relay/data` and can read `/dev/urandom`. After isolation it cannot create sockets, initiate connections to other services or run other programs.
- The network child accepts forwarded connections at `127.0.0.1:18795`, checks permissions with the main process and handles direct and relayed traffic. It sees both in plaintext. **Anyone who controls this process can read, alter or withhold edits, recordings, member information and invitations in transit.**

  They can also obtain `door.key`, relay tokens and server keys sent by members from process memory. These credentials let them impersonate members and read or write projects through the main process.
- After isolation, the network process cannot access project files directly, execute programs or create Unix sockets to local services. It can read name resolution settings from `hosts`, `resolv.conf`, `nsswitch.conf`, `host.conf` and `gai.conf` under `/etc`.

  The system can replace `resolv.conf`. To handle replacements, the process can read files accessible to the service user throughout the directory that holds the actual file, including subdirectories. Ubuntu defaults to `/run/systemd/resolve`. For a regular file in `/etc`, this covers all of `/etc`.

  This broader access applies only to `/etc` itself or a subdirectory of `/run`. If `resolv.conf` lives elsewhere or the service runs as root (which can bypass file permissions), access stays limited to the named files. Restart the service after a replacement to restore name lookups.

  The service refuses to start if this directory contains the data directory or server key.
- The network process can still send and receive UDP. Landlock ABI 4 and later block new TCP binds and allow connections only to the two TCP ports for the main process and internal relay. The default `iroh` mode also allows port 53 for DNS. The `none` mode excludes it.

  These rules check only port numbers. A compromised process can send data to those ports on any host or use UDP. **ABI 3 leaves TCP binds and connections unrestricted. The network process can connect to any TCP port on this or any other machine.**
- On first startup the main process creates `door.key` in the data directory. Only the owner can read and write this server identity file. Back it up with the projects. Never share it or enter it in **Key** in Moss.
- **Run the service only on a machine you trust and only if you trust everyone with login access.** While the service is down, any user might claim 18795 and receive plaintext from collaborators through Funnel. Before stopping the service manually, disable forwarding on 8443 and confirm the rule has disappeared.
- Anyone on the internet can reach 8443. Anyone with an invitation can join and edit the one project it names. Keep invitations out of logs, tickets and public chats.
- Only holders of the server key or server link can create projects and view the list. They can open every listed project. A project invitation works without that key. Changing the key invalidates old server links. Existing project invitations stay valid and members keep access.
- **The server owner can hear calls.** TLS through Funnel or QUIC over a direct connection encrypts voice in transit. Calls lack end-to-end encryption. Both server processes see unencrypted voice data. Anyone controlling the server or either process can listen, alter audio or impersonate a caller. Call only through a server you trust.
- The server forwards voice without recording it or writing it to disk. Logs show only that someone joined or left a call in a particular project. They omit identities and microphone status.
- Anyone with an invitation can use any name. The call list alone cannot tell you who is listening.
- Funnel uses a Let’s Encrypt certificate for TLS. `tailscaled` terminates TLS on this machine and sends plaintext TCP over loopback to `moss-server`. Never forward 18795 to the internet.
- The server stores projects and audio on disk in plaintext. Protect the host, disk and backups. Back up `~/moss-relay/data` and the keys regularly.

### If the server loses data

**Moss does not support restoring `~/moss-relay/data` from an old backup.** Rolling back can split a project’s history. Moss might even show sync as complete without detecting recordings the server lost. The only exception is the file `key` of a project.

If the server loses data, stop using the old invitations. Each Mac keeps its local project data. Compare everyone’s edits and recordings first. On a Mac with a complete copy, choose **File → Save As…**. Share the copy as a new project and send a new invitation.

### If nobody can read a change

Everybody’s Moss stops at the same place, and every new try stops there again. It says `A change of somebody else is damaged, …`, or it asks for a newer version although everybody already has the latest one. The server refuses damaged changes, but one from before Moss 0.2.15 may have stored one.

You can end the history of the project before that change. Edits that came after it are still in the copies of their authors, and their Moss sends them again.

1. Close the public entry point and stop the service, as in [Update, pause and uninstall](#update-pause-and-uninstall). Back up `~/moss-relay/data`.
2. Ask for the first change that this version cannot read. `1a2b3c4d` is how the name of the project’s folder begins. The service log names it whenever somebody joins.

   ```sh
   ssh '<ssh-host>' '~/moss-relay/bin/moss-server --history ~/moss-relay/data 1a2b3c4d'
   ```

   If somebody uses a newer Moss than the server, update the server first and ask again. An older server cannot read what a newer Moss writes, but the others can.
3. Keep only what comes before that change. If it has the number 57, this keeps 56 changes. The others go into a file beside the history, such as `changes.cut-1`. The command prints its name.

   ```sh
   ssh '<ssh-host>' '~/moss-relay/bin/moss-server --history ~/moss-relay/data 1a2b3c4d --cut-before 57'
   ```

4. Run the install command again with `--funnel`. Then everybody clicks **Try Again** in **Share**.

If somebody’s Moss could read that change, it has more than the server now, and the server refuses it. That person chooses **File → Save As…** and adds what is missing by hand.

## Update, pause and uninstall

When Moss changes the sync protocol, let both people finish syncing. Pause sharing and back up the server data and keys. Rebuild and install from code that matches both clients. After a successful build, the script saves the current executable as `~/moss-relay/bin/moss-server.previous` before replacing it.

Consecutive builds keep the first backup so an unverified build cannot overwrite it. Even if you stop the service first as shown below, the installer can roll back using that backup and the original service configuration. It tries to roll back if startup, the protocol check or the final listener check fails. Rollback restores only the executable and service configuration. Data and keys stay in place.

After a successful installation or rollback the installer removes the backup executable.

**Update the server first for voice calls.** Newer clients warn when the server is too old for calls. Projects and recordings still sync. Older clients can use the new server without calls. Rerun both build and install commands below so the service configuration updates along with the executable.

```sh
ssh '<ssh-host>' 'tailscale funnel --tls-terminated-tcp=8443 off'
ssh '<ssh-host>' 'tailscale funnel status'
# Continue only after the rule for 8443 disappears.
ssh '<ssh-host>' 'systemctl --user stop moss-relay.service'
# Back up the server before continuing.
scripts/relay/build-linux.sh '<ssh-host>'
ssh '<ssh-host>' 'loginctl enable-linger "$(id -un)"'
scripts/relay/install.sh '<ssh-host>' --funnel
scripts/relay/check.sh '<machine>.<tailnet>.ts.net:8443'
```

To close only the public entry point, run the first line above. Members with direct connections can keep syncing. To pause all sharing, stop the service too. To resume, rerun the install command with `--funnel`.

The uninstaller turns off a rule only when the hostname, port 8443 and forwarding target match the installation record. Once it confirms that 8443 is free, it stops and disables the user service and removes the executable. Projects and keys stay in place. If Tailscale is missing, the status is unclear, the rule belongs to another service or removal fails, the script keeps the service.

Check rule ownership with `tailscale funnel status` and resolve any conflict on 8443 before retrying.

```sh
scripts/relay/uninstall.sh '<ssh-host>'
```

Use the command below in place of the one above only to **permanently delete all Moss projects and the creation key on the server**. Copies already on Macs remain there.

```sh
scripts/relay/uninstall.sh '<ssh-host>' --delete-data
```

## Test on a Mac alone

These two commands need no SSH. The first builds the same minimal workspace on your Mac with `test-relay` for loopback tests only. Use this build only for testing. Direct connection tests require `--direct-lookup none`. The second starts the server in a temporary directory, tests TLS forwarding, certificate name mismatches and incorrect backend replies over loopback, then stops the server.

```sh
scripts/relay/build-linux.sh --local
python3 scripts/relay/test-local.py
```

In development tests, `state` omits invitations by default. The two-person test runner `run-two-windows.sh` sets `MOSS_DRIVE_INCLUDE_INVITE` to 1 for tests that need a full invitation and to 0 for `server.py`. If you set it yourself, limit it to a single run. You can omit the leading variable assignment in this example because the runner sets it automatically.

`MOSS_DRIVE_INCLUDE_INVITE=1 scripts/ui-tests/run-two-windows.sh target/pair scripts/ui-tests/regions.py`.

The script deletes the invitation line from the state file after reading it. Keep the test directory private.
