# Notes for agents

## Branches

- **`dev`** is the work branch. Push to it freely, or merge short branches into it.
  CI runs on every push to `dev`.
- **`main`** is what users have: only released code. It changes only by a pull request from
  `dev` (or an urgent fix, see below), and each merge to `main` is followed by a release.
- Merge `dev` into `main` with a **merge commit**, never squash or rebase. A squash makes the two
  branches different, and every later merge then has conflicts.
- After the release, bring `dev` up to `main`:
  `git checkout dev && git pull && git merge --ff-only origin/main && git push`.
- Urgent fix for users: branch from `main`, pull request to `main`, release, then merge `main`
  into `dev`.

## Versions and releases

- Every update ships as a **patch** release (0.2.0 → 0.2.1 → 0.2.2), unless the change is very large.
- When several patches have collected, the next release can be a **minor** one (0.3.0).
- **Juan decides minor and major bumps.** Ask him before you make one; do patches without asking.
- Release: merge `dev` into `main` (see Branches), then `gh workflow run release.yml --ref main -f version=X.Y.Z -f draft_release=true`.
  When every job passes, publish the draft (`gh release edit vX.Y.Z --draft=false --latest`).
- Update `packaging/RELEASE_NOTES.md` (it is the release text) and the version in `ui/Cargo.toml`
  and `engine/Cargo.toml` (the app compares it with the newest release to offer the update).
- Release file names are the same for every version (`Spotseek-macOS-arm64.zip`,
  `Spotseek-Setup-windows-x64.exe`, …): the app's updater, `install.sh`, `install.ps1` and the
  Homebrew cask find them by name. Do not rename them.
- Publishing the release starts `publish.yml`: the Homebrew tap and winget are updated.

## Package managers

- **Homebrew:** the cask (`packaging/homebrew/spotseek.rb.in`) goes to the
  `lopezlav/homebrew-tap` repository. `publish.yml` pushes it when the secret
  `HOMEBREW_TAP_TOKEN` is set (a fine-grained token with "Contents: write" on that repository).
- **winget:** the package is `Lopezlav.Spotseek`. The first version is sent by hand
  (`wingetcreate new <installer URL>`, then the pull request to microsoft/winget-pkgs); after it
  is accepted, `publish.yml` sends each new version when the secret `WINGET_TOKEN` is set (a
  classic token with `public_repo`, from an account with a fork of winget-pkgs).
- Without those secrets the jobs only print a notice.

## The app

- `ui/` is the app window (Rust, Rune). It runs the engine (`engine/`, Rust) as its backend:
  `spotseek-backend --cli <url> -o <dir> --events --ask [--manual]`. See the README, "The app window".
- The Go code (`main.go`, `internal/`, `cmd/`) is only the Mixxx server now; the app does not use it.
- Explore (the EXPLORE tab) needs no Spotify account: `spotseek-backend --explore` uses the anonymous
  token of Spotify's embed page and the web player's GraphQL queries (`engine/src/explore.rs`). The
  query hashes change when Spotify ships a new web player; the backend finds the new ones by itself
  and keeps them in `<config>/explore/queries.json`. Profiles and a personal home are not built yet
  (they may need a Spotify sign-in or the app's own Spotify keys). `SPOTSEEK_EXPLORE=1` opens the
  tab at launch; `SPOTSEEK_EXPLORE=spotify:artist:…` (or `search:words`) opens that screen. Scenes: `explore`, `explore-search`, `explore-artist`, `explore-album`,
  `explore-playlist` (pages from `ui/testdata/explore/`, no network).
- Explore's search can also ask YouTube Music (the "+ YOUTUBE MUSIC" check, off by default): no
  account and no API key, it uses the requests of YouTube Music's web player
  (`engine/src/ytmusic.rs`). Results are songs and videos (uploads: bootlegs, edits, sets). The
  list "More on YouTube Music" leaves out the ones that the Spotify results of that search
  already show (the first artist, the whole title and the length; `more_on_youtube` in
  `ui/src/explore.rs`), and it puts uploads first. It makes no claim that Spotify does not have
  a song: a measurement showed that Spotify has most of the songs in it. The ONLY YOUTUBE filter
  shows all.
  A YouTube result (`youtube:video:ID`), or a pasted YouTube link, is downloaded from that exact
  video with yt-dlp: no Soulseek search, and no Soulseek sign-in. Without yt-dlp the check is
  off and says so; the rest of the app works. `SPOTSEEK_EXPLORE=youtube:words` opens that search
  at the ONLY YOUTUBE filter. Scenes: `explore-youtube`, `explore-youtube-only`,
  `explore-youtube-off`. The fixtures have invented uploader names: keep it so (the repo is public).
- YouTube Music pages in Explore: a press on a YouTube result opens the page of its artist or
  of the channel that uploaded it (`youtube:channel:UC…`), and an artist's albums open too
  (`youtube:album:MPREb_…`); `yt_open` in `engine/src/explore.rs`. A channel shows all its
  uploads (up to 200, from yt-dlp's list; YouTube Music itself gives 10). DOWNLOAD ALL on a
  YouTube album downloads each song from its own video. `SPOTSEEK_EXPLORE=youtube:channel:UC…`
  opens one; scene `explore-channel`. The test files in `engine/testdata/ytmusic/browse_*.json`
  have invented names and ids.
- A download from Explore stays in Explore (`dl_uri`, `dl_queue` and `dl_state` in
  `ui/src/model.rs`): a bar at the bottom shows the session, each song shows its state, more
  items wait in a queue, and the session asks no question. DETAILS or the PASTE tab shows the
  usual download screen of the same session. `SPOTSEEK_EXPLORE_DOWNLOAD=uri,uri` presses DOWNLOAD
  at launch (with `SPOTSEEK_EXPLORE`). Scenes: `explore-downloading`, `explore-downloaded`.
  A test window with a temp `SPOTSEEK_CONFIG_DIR` still signs in to Soulseek with the account
  of the conf file: use YouTube links for such tests when Juan uses the app.
- A page that is private or gone says so (`not_found` from the backend; scene
  `explore-private`). `SPOTSEEK_EXPLORE_DEBUG=1` prints the start of Spotify's raw answers.
- DELETE on a downloaded song (details panel, Explore rows and player) asks first, then moves
  the file to the system trash (`delete_file` in `ui/src/model.rs`). Scene: `explore-delete`.
- Every converted file has the wanted bitrate (320 kbps by default), from YouTube too; only an
  mp3 that is already at or below it is copied as it is.
- A downloaded song drags out of the window as its file (`drags` in `ui/src/view.rs`), into a DJ
  program or Finder. macOS only: Rune starts no system drag on Windows and Linux yet.
- Try a branch as an installed app: `scripts/install-dev.sh` builds the checkout as
  `~/Applications/Spotseek Dev.app` (blue icon with DEV, own data folder
  `~/Library/Application Support/Spotseek Dev`, no update check) and opens it. It does not touch
  /Applications/Spotseek.app. Do not download in both apps at once (one Soulseek login).
- Headless screens: `cd ui && cargo run --release -- --snap out.png --scene <name>` (`--list-scenes`).
  `SPOTSEEK_LANG=es` renders the Spanish text.
- Texts are in English and Spanish (`Lang::t(en, es)`). Spanish is neutral with "vos":
  pegá, buscá, apretá, elegí — with the correct accents.
- Tests: `cd engine && cargo test --release`, `cd ui && cargo test --release`, and `go test ./...` (Mixxx server).
- Updates: `SPOTSEEK_UPDATE_URL=<path to a release JSON>` points the updater at a test release;
  `SPOTSEEK_NO_UPDATE_CHECK=1` turns the launch check off. Test the install on a copy of the app
  in a temp folder, never on /Applications.
- Live Soulseek tests: use 1 to 3 track links. The server bans an account for 30 minutes after
  more than 34 searches in 220 seconds, and one account can be online in one place only.
