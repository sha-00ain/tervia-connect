# Tervia Connect feature status (0.20.0)

## Built and checked in a test environment (13)
One-time code, browser viewer, direct P2P, cloud rendezvous, several viewers, screen view, host file download,
device pairing, HTTPS, own relay, connection log, connection doctor, viewer-to-host chat.

## Built, not yet tried on real devices (31)
Mouse and keyboard, multi-monitor, quality and statistics, upload and drag-drop, clipboard, host-to-viewer chat,
recording, screenshot, zoom and fullscreen, shortcuts, touch and phone keyboard, auto reconnect, Windows H.264,
WebRTC video, TURN, system audio, tray with indicator and panic hotkey, installer and portable, virtual display,
Tailscale mode, view-only, QR code, Windows app window, terminal mode, Android controller, Android screen share,
unattended password, remote power actions, Wake-on-LAN, saved devices, Welcome/About/Support/Feedback/links.

## Added in 0.15.0, not yet tried on real devices (10)
Auto start, accept/deny prompt, permission switches, paired devices only, 2FA, file manager, command terminal
(one command at a time), processes and system info, upload pause/resume, block local input.

## Added in 0.16.0, not yet tried on real devices (6 complete)
Black screen, online status, wake from the viewer, Bangla interface, microphone talk, mass install options.

## Added in 0.17.0, not yet tried on real devices (4 complete)
HEVC/AV1, auto update (`--update`), drawing on the host screen, Android direct P2P.

## Added in 0.18.0, not yet tried on real devices (6)
Android share-to-viewer files and clipboard, printing on either side, resolution choice, local API,
account with device sync, Linux app window.

## Added in 0.19.0, not yet tried on real devices (2)
Team device sharing (roles with teams), Windows service for the sign-in screen and administrator prompts.

## Added in 0.20.0, not yet tried on real devices (2)
Linux/macOS H.264 through an installed ffmpeg (tested with the software encoder only, no GPU);
macOS build (compile check passed; no app window or tray on macOS).

## Partly built (2)
iOS (paused, not built in CI); signed releases (Android; Windows waits for SignPath approval).

## Not built (1)
USB redirection (needs a signed kernel driver and a native viewer).
