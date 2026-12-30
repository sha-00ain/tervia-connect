# Tervia Connect
Lightweight open-source remote desktop in Rust.

Run: `tervia-connect [ip:port] [--view-only]`, then open the printed address.


Non-loopback addresses use HTTPS with a self-signed certificate: compare the printed fingerprint in the browser warning.
Files in `Downloads/TerviaShare` can be downloaded by a connected viewer.

Run `tervia-connect --doctor` to find setup problems. Events are logged in `~/.tervia/log.txt`.

## Over the internet
Easiest, no server needed: install Tailscale on both devices, run `tervia-connect --tailscale`, open the printed address.
Virtual display (Windows, as administrator): `tervia-connect --install-virtual-display` (MIT Virtual Display Driver).

Without Tailscale, use your own relay:
On a server with a public IP: `TERVIA_RELAY_KEY=<long secret> tervia-relay 0.0.0.0:7443 0.0.0.0:7400`.
On the host, set the same variable and run `tervia-connect --relay=SERVER:7400`. Open `https://SERVER:7443`.

## Cloud (no VPS, no extra app for users)
Add repository secrets `CLOUDFLARE_API_TOKEN`, `CLOUDFLARE_ACCOUNT_ID`, run the "Deploy cloud" workflow, then set the repository variable `TERVIA_CLOUD` to the Worker URL and rebuild.
Screen, input and files travel directly between the devices (WebRTC). The Worker only introduces them.
For networks that block direct connections, add the Worker secrets `METERED_APP` and `METERED_API_KEY` (metered.ca free plan), or `TURN_KEY_ID` and `TURN_KEY_API_TOKEN` (Cloudflare, needs a card). Without them the app still works.

Modes: app window (no options), terminal (`--cli`), browser viewer. `--set-password` enables unattended access, `--wake=MAC` wakes a PC on the LAN.

Options: `--ask`, `--paired-only`, `--no-files`, `--no-clipboard`, `--no-power`, `--allow-terminal`, `--view-only`; keep them with `--save-options ...`. Also `--autostart`, `--setup-2fa`.

Mass install: `TerviaConnect-Setup.exe /VERYSILENT /OPTIONS="--paired-only --ask"`. Release: push a tag such as `v0.16.0`.

`--install-admin-task` (administrator prompt) starts it with admin rights at sign-in. `--api=PORT` opens the local API. The Linux build needs WebKitGTK 4.1.

Windows service (sign-in screen and UAC): copy the exe into Program Files, `--set-password`, then as administrator `--install-service`. Remove with `--uninstall-service`.

Linux and macOS send H.264 when an installed `ffmpeg` has a GPU encoder (VAAPI, NVENC, VideoToolbox); otherwise JPEG.
