# Share a plug-in

The plug-in is not in the song. Collaborators hear a rendered file of it, and cannot turn its knobs unless they install it. So give them a link, if the person wants to publish it. Ask first: a repository and a release are public, and the person's name and account are in them.

1. A public repository on GitHub with the source, a licence that fits everything inside, and a README: what it does, which Mac and macOS it needs, how to build it.
2. Write the address into the plug-in before you build: in Info.plist as `<key>MossPluginSource</key><string>https://github.com/OWNER/REPOSITORY</string>`, for all three formats, and in the `url` of the CLAP descriptor or of the VST3 factory. Nothing after the name of the repository.
3. Build for both processors (`-arch arm64 -arch x86_64`) in release mode, without paths or names of your Mac inside: `strings` shows them.
4. Sign. With a Developer ID of the person: `codesign --force --options runtime --timestamp --sign "Developer ID Application: …" Name.clap`, then notarize it with `notarytool` and staple it. Keys and passwords are entered by the person alone. Without one, sign with `--sign -` and say in the README that macOS will warn. Never tell people to switch off a protection of macOS.
5. One zip for each format: `ditto -c -k --keepParent Name.clap Name-1.0.0-macos.clap.zip`. Nothing but the bundle inside.
6. A release with a tag `v1.0.0` that equals the version in the plug-in, the zips as files, and the SHA-256 of each (`shasum -a 256`) in its text. Never replace the files of a release. Make a new version.

Moss does not download plug-ins yet. Until it does, send collaborators the address of the release. They unpack the bundle into `~/Library/Audio/Plug-Ins/CLAP` (`VST3`, `Components`) and use Settings → Plug-ins → Scan New and Failed Plug-ins for CLAP and VST3. Audio Units follow the macOS registry.
