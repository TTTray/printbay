# Print Bay

A dashboard for 3D printers: watch, control, queue, slice, record. Also tracks spools, costs, failures and maintenance. Klipper (Moonraker), Bambu Lab and OctoPrint.

![Print Bay on a phone, with simulated printers](new-screens.jpg)

**[Try the demo](https://tttray.github.io/printbay/)** with pretend printers, in your browser.

Two containers:

| | What it does | Needed for |
|---|---|---|
| `printbay-core` | The page, login, printers, cameras, files, queue, timelapses, alerts | Everything. The only one other people can reach |
| `printbay-worker` | OrcaSlicer, failure detection, Bambu's plugin | Slicing, failure detection, Bambu printers with Developer Mode off |

## Start it

```sh
docker/build.sh          # both images. "docker/build.sh core" for the dashboard only
docker compose -f docker/compose.yml --profile helper up -d
docker logs printbay-core
```

The log shows a one-time setup code. Open http://localhost:8090, enter the code, choose a password and scan the QR code with an authenticator app. Then add printers under Settings.

Dashboard only: set `WORKER_URL=` (empty) in `docker/.env` and leave out `--profile helper`.

## Settings in `docker/.env`

| Name | Meaning |
|---|---|
| `WORKER_KEY` | Shared by the two containers. Made by `build.sh` |
| `BIND`, `PORT` | An extra address to listen on, besides this computer itself, and the port (default `8090`). A Tailscale address keeps it private and encrypted. `0.0.0.0` does not work here; use this computer's own network address to open it to your home network, without encryption |
| `PUBLIC_URL` | The https address, like `https://print.example.com`. Turns on passkeys and phone notifications |
| `TRUSTED_PROXIES` | The proxy manager's address. Only this address may say who the visitor is. Without it, every visitor looks like the proxy and shares one lockout |
| `DATA` | Where data goes. Default `docker/data` |
| `FOLDER` | A folder of models to work from, like `/mnt/user/Share/3D`. `RUN_AS` must be able to read and write it |
| `FOLDER_NAME` | What the page calls it. Default `My folder` |
| `RUN_AS` | User and group, like `99:100` on Unraid. Must own the data folder |
| `TZ` | Time zone |

Locked out? `docker exec printbay-core /printbay invite` prints a new setup code for a new account.

## Health checks

Every minute Print Bay checks each printer (reachable, connection dropping, faults, heaters off target, camera and failure checks during a print), the helper, the Bambu account, storage, memory, the database, failed sign-ins, the queue and the bots. Trouble is sent once to every alert service after two bad rounds, and once more when it is over. A short report goes out each morning at 9. Ask any time with `/health`, or see Settings, Health. Print Bay cannot report that its own server is down: no morning report means go and look.

## Bambu printers

- **Bambu account** (Developer Mode off): Settings, Bambu. Works from any network. Uses Bambu's own plugin, the one OrcaSlicer uses.
- **Developer Mode on**: address and access code are enough, no helper needed.
- **Camera**: comes through the Bambu account by itself, with no access code and nothing to turn on. With an access code and LAN Only Liveview on, Print Bay reads it straight from the printer first and uses the account only if that fails.

- **Speed**: 30 to 150% during a print, or Bambu's own presets. The percentage has only been tried on a simulated printer so far.

## Print from OrcaSlicer

Settings, Account shows the lines to paste for each printer. The host type is OctoPrint. For a Bambu printer, first turn on "Use 3rd-party print host" and "Use 3MF instead of G-code" in the printer's settings in OrcaSlicer. Tested with OrcaSlicer 2.5.4 on simulated printers.

## Alerts and bots

Settings, Alerts. Telegram, Discord, Slack, ntfy, Pushover, Gotify and webhooks, any number of each, each with a test button. Notifications straight to a phone or browser need `PUBLIC_URL`; on an iPhone the page must also be added to the Home Screen.

For Telegram, paste the whole message from @BotFather, then open your bot and press Start. Print Bay finds your ID by itself.

Telegram and Discord can take commands: `status`, `health`, `photo`, `speed`, `pause`, `resume`, `cancel`, `clear`, `files`, `print`, `queue`, `light`, `cool`, `power`, `spools`, `stop`, `help`. Telegram uses `/`, Discord uses `!`. Only the ID you enter is obeyed. Print, cancel and stop ask first, buttons expire, and commands older than 90 seconds are ignored. Give Print Bay its own Telegram bot: two programs cannot read the same one.

## Smart plugs

Edit a printer, Power. Tasmota, Shelly Gen2 or newer, Home Assistant, or Klipper's own power control. Turning off normally waits for a cool nozzle; "Cut power" does not wait.

## Your own folder

Set `FOLDER` and Files gets a second tab for it. Browse, search, upload, rename, move and delete there, and slice or print straight from it. Nothing is copied: a sliced file is saved next to its model, and a file you open appears in Print Bay's list while staying where it is. If a file was saved again after you opened it, Print Bay asks you to open it again before printing. Nothing is written over, and deleted things wait 30 days in `.deleted` inside the folder. Links that lead out of the folder are ignored. View-only accounts cannot open it.

## AI agents

Print Bay is an MCP server, so AI agents can run the printers: watch, print, move, heat, send G-code, slice, queue, and change printer settings. Switch it on under Settings, AI agents, make a key for each agent, and give the agent the address and key shown there. For Claude Code:

```sh
claude mcp add --transport http print-bay https://<your address>/mcp --header "Authorization: Bearer <key>"
```

A second switch lets agents in without a key over Tailscale, and from the home network when they reach Print Bay directly by its IP address. A public address always needs a key, because proxies can be made to pass on a false address. A third switch adds accounts, passwords, keys and alert settings. What they do is in the activity log under their name.

Large files: `curl -T part.stl https://<your address>/mcp/files/part.stl -H "Authorization: Bearer <key>"`. Add `?folder=PATH` to save it in your own folder.

## People

Settings, People. An invite is either full access or view only. The server refuses every change from a view-only account.

## Updating and backups

Stop, copy `DATA`, build, start. New columns are added to the database by themselves. A print keeps going, and its timelapse carries on, across a restart. Copies of each Klipper printer's settings files are in `DATA/core/backups`, also under Maintenance.

## Private https with Tailscale

```sh
tailscale serve --bg --https=8450 http://127.0.0.1:8090
```

Then set `PUBLIC_URL=https://<machine>.<tailnet>.ts.net:8450`, `TRUSTED_PROXIES=172.27.90.1` (this computer, as the container sees it) and `BIND=127.0.0.1`, and start again. Only devices on the tailnet can open it. Phone notifications and passkeys work.

## Behind a proxy manager

Turn on websockets for the host, set the largest upload (`client_max_body_size 1g;`), and turn off request buffering (`proxy_request_buffering off;`). Set `PUBLIC_URL` and `TRUSTED_PROXIES` (several addresses with commas). Passkeys work only on the `PUBLIC_URL` address; password and code work on every address. The worker must never get a public address.

## Work on it

```sh
cd web && npm ci && npm run build && cd ..
cargo build
tests/all.sh             # all suites at once, about a minute, on simulated printers
```

`tests/worker.mjs` runs when `PW_ORCA`, `PW_PROFILES`, `PW_MODEL`, `PW_BAMBU_HOST` and `PW_BAMBU_LIB` are set (`bambu-host/fake.cpp` is the stand-in plugin). A new kind of printer is one file in `core/src/driver/`.

## License

Copyright (C) 2026 TTTray

Print Bay is free software: you can redistribute it and/or modify it under the terms of the GNU Affero General Public License as published by the Free Software Foundation, either version 3 of the License, or (at your option) any later version. It comes WITHOUT ANY WARRANTY. The full text is in [LICENSE](LICENSE).

In short: anyone may use, change and share it, even for money. Whoever passes it on, or lets other people use a changed version over a network, must give those people the complete source code under this same license. If you change Print Bay and let others use it, point the "Source code" link under Settings, About at your version.

A few parts belong to others and keep their own terms: see [THIRD-PARTY.md](THIRD-PARTY.md). The detection model and `bambu-host/params.h` are under version 3 only, so the whole, with those parts, is under version 3. Bambu's network plugin is not free software and is not included. The helper downloads it from Bambu Lab.
