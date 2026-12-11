# Official client UI reference (Sober captures)

This file is a behavioural and visual reference for the official Roblox client's UI,
captured from the official Android client running under Sober on Linux. It exists so
the rustblox host can be compared against the real chrome: layouts, sizes, hit targets,
font sizes, surface treatment, input behaviour and transitions.

The captures themselves are local only. They live in the git-ignored `rbx-reference/`
directory at the repository root and are **not committed**; this document contains no
Roblox images, Lua, fonts or other assets. Do not copy Roblox's trade dress into
rustblox's own fallback chrome: `docs/spec/ui-design.md` remains authoritative for that.
The measurements below are comparison data, not design tokens.

## 1. Client under test and caveat

| Item | Value |
|:--|:--|
| Runner | Sober 1.8.0, Flatpak `org.vinegarhq.Sober` (`app/org.vinegarhq.Sober/x86_64/stable`, commit `1a6c532f7b03b14e15e97fae97d728fd4fc6f2e307860c671f6390d724696b52`) |
| Client | Roblox Android build, client version `2.748.1527 (769d4c)` (from the in-client Help page) |
| Server | `0.750.0.7502040/x86_64 (088616)`, channel `production`, place version 872 |
| CoreScripts | `80471914653504.18330` (from the in-client Help page) |
| Place | "Steal An Egg!" (public, 91% rating, ~784K active at capture time; server size 7; genre Tycoon) |
| OS/session | Linux 7.3.8, niri Wayland, XWayland `DISPLAY=:0`, X11 window class `sober` |
| Window | Sober client area **1248 x 1331**; niri tile 1256 x 1364 (4 px gaps; the 25 px niri title bar is outside the captured client area) |
| Sober config | `enable_hidpi: false`, `touch_mode: "off"` for the main set, `"on"` only for the touch set; `graphics_optimization_mode: "balanced"`; `use_console_experience: false` |
| UI scale | **1.0**. One image pixel is one client pixel; there is no fractional scaling. Text sizes below are rendered pixel heights. The 60 px in-game top bar is a 2026 Android layout constant, not a 2x scale of a desktop bar. |

**Important:** this is the Android/tablet runtime, not the pinned Windows build
`0.750.0.7502041`. The top-level layouts differ from the Windows client (notably the
LuaApp home, the in-game menu, and touch-mode layouts). Use these captures for chrome
behaviour, component structure and relative geometry; do not treat them as pixel-exact
Windows parity. The pinned Windows build remains the parity target in `AGENTS.md`.

## 2. Method

- Launched with `flatpak run org.vinegarhq.Sober`. The session cookie was already present;
  no credentials were entered. The client used the existing account `000`.
- The client exposed an X11 window, so screenshots used
  `import -window <window-id> <file>.png` for the exact client area. `grim` was used only
  for full-screen orientation shots (not kept). `import` captured GPU-rendered content
  correctly under niri/XWayland.
- Input used python-xlib XTest against the `sober` X11 window: pointer warps relative to
  the window, button 1/3 press and release, wheel buttons 4/5, key press/release, and
  held keys. This worked for clicks, wheel scrolling, right-drag camera rotation,
  movement and Escape. `ydotool`/`wtype` were not needed and are not installed.
- Window resize used niri IPC while the Sober window was focused:
  `niri msg action set-column-width 900|1600|1256`. Closing used
  `niri msg action close-window`.
- The client renders its own cursor glyph (arrow, hand, reticle). Moving the X pointer
  outside the window leaves the last glyph in place in `import` captures; a glyph may
  therefore appear at the last interaction point. It is not part of the layout.
- Chat and age verification were **not** attempted. The account is age-gated for chat;
  no identity information was entered and no Continue button on an age check was pressed.
- No purchase or post was made. A Buy Robux webview was opened once by a neighbouring
  LuaApp top-bar icon and immediately closed; it is not part of the kept capture set.
- The Sober config was restored to `touch_mode: "off"` after the touch-mode set. The
  in-game client setting `Performance Stats` was On at join and was switched Off for
  clean captures; `Maximum Frame Rate` was changed from the unset "Choose One" value to
  "Default (60 FPS)". Those are per-account client settings, not repository changes.

## 3. Capture index

All files are in `rbx-reference/` unless stated. Unless noted, viewport is 1248 x 1331.
"Step" summarises how the screen was reached.

### 3.1 LuaApp (mouse / tablet layout)

| File | Viewport | Step | What it shows |
|:--|:--|:--|:--|
| `01-luapp-home.png` | 1248x1331 | Launch, home, top of feed | Left nav rail (Home/Charts/Avatar/Chat), account banner, friends row, 2-column recommended feed, right avatar pane. |
| `111-luapp-home-continue.png` | 1248x1331 | Home scrolled down | Recommended second row and Continue row with **Steal An Egg** as the first item; Suggested/Last Played tabs; bottom of the left rail and avatar pane. |
| `02-luapp-charts.png` | 1248x1331 | Click Charts in the nav rail | Charts page: title, Computer/All Locations filters, 4-column tile feed (Top Trending, Up-and-Coming, Top Playing Now, Fun with Friends). |
| `08-game-details.png` | 1248x1331 | Click the Steal An Egg tile | Game details top: blurred hero, close X, game icon/title, Play/invite/more, rating/active/Notify/Favorite/Share/Report chips, 848x469 media carousel, Events, start of Description. |
| `09-game-details-desc.png` | 1248x1331 | Scroll the details page | Sticky 80 px header (X, Play, invite, more, centered game icon/title), media carousel under it, Events card, Description, Store. |
| `10-game-details-lower.png` | 1248x1331 | Scroll further | Store items, Information rows (Visits, Maturity, Developer, Server Size, Genre, Subgenre, Created, Updated, Voice Chat, Camera, Store, Badges, Servers), People Also Join. |
| `11-after-play-0_7.png` | 1248x1331 | Click Play, +0.7 s | Details page with the Play button pressed/joining state; sticky header. |

### 3.2 Join and loading

| File | Viewport | Step | What it shows |
|:--|:--|:--|:--|
| `113-joining-loading.png` | 1248x1331 | Play, +1.2 s | Full-screen loading overlay: blurred game art, centered dark 1200x172 band, 200x200 game icon, title/subtitle, bottom "Joining server". |
| `12-loading-2s.png` | 1248x1331 | First join, +2 s | Same loading overlay from the first join, showing the state is unchanged after 2 s. |
| `13-loading-5s.png` | 1248x1331 | First join, +5 s | Same overlay at +5 s; no spinner/progress element; join completed by +9 s. |
| `14-ingame-first-join-toast.png` | 1248x1331 | First join, +9 s | First in-game frame: grouped top bar, expanded locked chat panel, 2-slot hotbar, Performance Stats strip, and a "Badge Awarded" notification toast at the bottom right. |

### 3.3 In-game chrome

| File | Viewport | Step | What it shows |
|:--|:--|:--|:--|
| `114-ingame-default.png` | 1248x1331 | Rejoin, default view | Clean in-game default: floating grouped top bar, collapsed locked-chat header, 2-slot hotbar, game HUD. No stats strip. |
| `118-ingame-chat-open.png` | 1248x1331 | Click chat icon after Resume | Chat icon toggled the expanded locked-chat panel (dark 476x336 body, "Unlock chat" button); character holds the stick; hotbar slot 1 selected. |
| `63-hotbar-tool-equipped.png` | 1248x1331 | Click hotbar slot 1 | Tool equipped: stick in hand, slot 1 highlighted with a 64x64 white border, slot 2 shows a stacked-item count; 2-slot hotbar. |
| `53-hotbar-expanded-inventory.png` | 1248x1331 | Click top-bar backpack icon | Hotbar expanded from 2 to 10 slots (1-0); the place's own "All Items / Pets / Eggs / Gear" inventory sheet opened over the lower left. No separate Roblox backpack grid was visible. |
| `64-ingame-hamburger-menu.png` | 1248x1331 | Click the hamburger (three-line) icon | 394x554 dropdown: Friends chat, Shop (New), Self View, Switch avatar, Music, Captures, Report, Leaderboard, Emotes, Respawn. |
| `72-ingame-leaderboard.png` | 1248x1331 | Hamburger menu -> Leaderboard | Top-right in-experience stat board: 308x195 panel, "People" header, Money/s and Speed columns, 4 rows, close X. |
| `70-age-check-modal.png` | 1248x1331 | Click the friends/party-chat icon (two-person icon at 187,40) | Centered ~448x422 age-check modal over the dimmed game: shield/chat illustration, "Let's check your age so you can use chat", body copy, Continue button, X. No credentials entered. |
| `115-menu-people.png` | 1248x1331 | Escape (or logo) opens the Roblox menu | Full escape-menu sheet on the People tab: 5 tabs, Join or Invite, 6-player list (last row clipped by the list viewport), action bar (Leave/Respawn/Resume). |
| `116-leave-confirmation.png` | 1248x1331 | Menu -> Leave (217,1200) | Leave confirmation: dimmed game, centered prompt "Are you sure you want to leave the game?", Leave (focused, dark blue) and Don't Leave. |
| `84-resize-900.png` | 900x1331 | niri column width 900 | In-game at 900 px: fixed-size top bar left-anchored, expanded chat panel 360 wide, hotbar centered, game HUD reflows. |
| `85-resize-1600.png` | 1600x1331 | niri column width 1600 | In-game at 1600 px: top bar still left-anchored at the same pixel positions, hotbar centered at 800, chat collapsed to text-only, extra world visible, no scaling. |
| `86-resize-restore.png` | 1256x1331 | niri column width 1256 | After restoring width: same fixed-px anchoring; chat remains in the collapsed text-only state. |
| `87-right-drag-camera.png` | 1256x1331 | Right-button drag 700,700 -> 1000,700 | Camera orbited around the character; view changed relative to 86. |
| `88-shift-mouse-lock.png` | 1256x1331 | Hold Shift and move the pointer | Cursor switched to a small circular reticle at the pointer; the camera did not rotate during the motion. |

### 3.4 Escape-menu tabs

| File | Viewport | Step | What it shows |
|:--|:--|:--|:--|
| `115-menu-people.png` | 1248x1331 | People tab (default) | Player list, Join or Invite, view toggle, action bar. |
| `29-menu-settings-audio.png` | 1248x1331 | Settings tab, top | Audio, Chat & Language, Display & Graphics (top half); segmented sliders, toggles, dropdowns; translucent sheet over the game. |
| `39-menu-settings-display.png` | 1248x1331 | Settings tab, scrolled | Display & Graphics section at the top of the content (Fullscreen through Haptics) and start of View & Controls; a Maximum Frame Rate tooltip/value is visible. |
| `30-menu-gallery.png` | 1248x1331 | Gallery tab | "Video" section, Record Video button, large empty gallery panel with placeholder text. |
| `31-menu-report.png` | 1248x1331 | Report tab | "What do you want to report?" with Text chat / Someone playing / The game or experience rows; info icon. Nothing was reported. |
| `32-menu-help.png` | 1248x1331 | Help tab | Three-column keyboard/gamepad reference and the client/server/CoreScript version footer. |

### 3.5 Touch-mode set (Sober `touch_mode: "on"`, same 1248x1331 viewport)

| File | Step | What it shows |
|:--|:--|:--|
| `90-touch-home-age-modal.png` | Launch in touch mode, modal still up | Touch home with the "Stay in the game" age-check variant: lock icon, "Complete an age check to unlock more games.", Unlock, X. |
| `91-touch-home.png` | Close the modal | Touch/tablet home: ROBLOX wordmark, For you/Plus New tabs, account banner, friends row, large 2-column Recommended grid, Continue row, bottom Home/Charts/Avatar/Chat nav, floating "..." button, right avatar pane. |
| `94-touch-game-details.png` | Continue -> Steal An Egg | Touch game details: full-bleed hero, X, 200 px icon, 240x60 Play, rating/active/Notify/Favorite/Share/Report, 848x469 media, Events, Description. |
| `98-touch-ingame.png` | Play and join | Touch-mode in-game default: same grouped top bar, collapsed locked-chat header, game HUD and 2-slot hotbar (no virtual joystick/jump button was visible). |
| `99-touch-menu-people.png` | Logo/Escape | Touch-mode Roblox menu People tab: full-height sheet, 6-player list, action bar at 1180. |
| `100-touch-ingame-chat.png` | Resume from the menu | Touch-mode game with expanded locked chat panel and hotbar; "Unlock chat" button. |

## 4. Measured layout

All coordinates are client pixels at 1248 x 1331 unless the file is one of the resize
captures. Values marked "approx." were measured from the image edges to the nearest
pixel; the rest are direct rectangle reads.

### 4.1 LuaApp home, mouse/tablet layout (01, 111)

- Three columns: left nav rail `x = 0..72`; content `x = 72..840`; avatar pane
  `x = 840..1248` (408 wide ≈ 32.7% of the viewport). Page background `#121215`;
  pane surface `#303138`.
- Nav rail: 72 px wide, 1 px right hairline. Top menu/hamburger button at (36,18) with a
  blue notification dot. The content top bar carries the ROBLOX wordmark at
  (104,14)-(204,40). Items are icon + 11 px label: Home icon at (36,64), label at y=83;
  Charts (36,126)/(145); Avatar (36,187)/(207); Chat (36,249)/(269). A bottom "sliders"
  icon sits at (36,1250) with no label. The selected item is a 48x48 white rounded square
  behind the icon (observed on Charts in 02); the icon flips to black and the label is
  white.
- Content padding: 32 px left/right; usable content `x = 104..808` (704 wide).
- Content top bar is 64 px tall. Search, settings and bell glyphs are 24 px, about 53 px
  apart at centers (685,28), (738,28), (784,28); the bell carries a blue "30" badge at
  (786,10)-(810,26).
- Home tab strip: centered "For you" tab at y=82 (approx.), 16 px, with a 2 px white
  underline at y=117 spanning the 704 content width; "Plus New" sits to the right with a
  new-item marker. The Charts page instead uses a left-aligned 20 px bold title "Charts"
  at (104,24) and filter pills at y=62.
- Account banner: `x = 104..808`, `y = 142..254` (704x112), 8 px radius, surface close to
  the page background with a 1 px border. Lock glyph 18 px at (120,164); title 15 px bold
  at (148,162); body 13 px at (148,184); "Unlock" button 66x32 at (137,207)-(203,239),
  6 px radius, dark fill, 12 px label.
- Friends row: `y = 286..350`. 64 px circles with 40 px gaps at x=104 (Add friends,
  dashed border, plus glyph), 224, 328, 432, 536, 640, 744; an eighth item at 848 is
  clipped by the avatar pane. Online dots are 14 px at the bottom-right, observed green
  `#37C07E`. Labels are 11 px, up to two lines, at y=394; the first friend label wraps
  ("rev0z" / "UPD 8] Build...").
- "Recommended For You" is 15 px bold at (104,452); a "..." at (782,452).
- Recommended grid: two columns of 328x185 thumbnails at x=104 and x=456, y=482; 24 px
  column gap; labels 15 px at y=682; rating line 11 px at y=704. Second row at y=750,
  labels at 951/972. The feed continues below the fold.
- "Continue" is 15 px bold at (104,1040); chevron at (174,1032). Suggested tab is
  96x32 at (104,1068); Last Played is 128x32 at (208,1068). The selected tab is the
  light/white one with black text (Suggested in 01/111); the other is dark.
- Continue row: 150x150 thumbnails at x=104, 278, 452, 626, y=1116; 2-line labels at
  y=1288; the fifth item is clipped at x=800..840. The row is horizontally scrollable.
- Avatar pane: 1 px divider at x=840; 40x40 user head at (864,16); display name 13 px at
  (912,26); expand glyph 24 px at (1190,18); 3D avatar centered; 32x32 chevron button at
  (1200,680); "Edit Avatar" 150x32 at (927,1288)-(1077,1320).
- Charts page (02): left title "Charts" 20 px bold at (104,24); filter pills ~128x36 at
  y=62; section headings 15 px bold at y=132, 413, 732, 1027 with chevrons and info
  circles; 4-column 160x160 tiles with 16 px gaps; labels 13 px and ratings 11 px below.
  Four columns fit at x=104, 280, 456 and 632; a fifth column peeks at x=808 and is
  clipped by the avatar-pane divider.

### 4.2 LuaApp home, touch layout (91)

- No left rail. Content `x = 0..840`; avatar pane still `x = 840..1248` (408 wide).
- Top brand "ROBLOX" (wordmark) at (24,18), 24 px tall; search/settings/bell at
  (685,24)/(738,24)/(784,24), 24 px, blue badge on the bell. "For you" tab at (24,64) 16 px
  with a 2 px underline at y=88 spanning `x = 24..816`; "Plus New" to the right.
- Account banner `x = 24..816`, `y = 88..158` (792x70): lock 18 px at (40,112), title
  15 px at (70,102), body 13 px at (70,124), Unlock 66x32 at (735,108)-(801,140).
- Friends row `y = 190..254`: 64 px circles at x=40, 146, 252, 358, 464, 570, 676 (42 px
  gaps), labels 11 px at y=270; online dots green.
- "Recommended For You" at (40,290) 15 px bold. Two-column grid of 390x220 tiles at
  x=40 and x=450, y=312; labels at 524/544. Second row at y=560. The right tile touches
  the pane divider at x=840.
- "Continue" at (40,1180); Suggested/Last Played tabs at y=1210; 150x150 thumbnails at
  y=1240, partly behind the bottom nav.
- Bottom nav: `y = 1270..1331` (61 px), background `#121215`, 1 px top hairline. Four
  items, each 210 px wide: Home icon 24 px at (40,1288), label 11 px at (40,1310);
  Charts (273), Avatar (506), Chat (739). Home is white/active; others muted. A floating
  52x52 "..." button sits at (832,1238)-(884,1290), crossing the content/pane boundary.
- Avatar pane and its controls are identical to the mouse layout.
- "Stay in the game" modal (90): approx 448x420, centered on the home, 16 px radius,
  fill `#191A1F`; X 16 px at (833,468); lock-in-shield/chat illustration ~170x140 at
  (520,480); title 22 px bold; body 13 px; Unlock button 440x40 at (404,779)-(843,818),
  fill `#335FFF`; dim scrim over the home.

### 4.3 Game details (08, 09, 10) and touch variant (94)

- Page background `#121215`. Content column 848 wide, `x = 200..1048` (68% of width),
  with 200 px side margins. Hero is full-bleed, `y = 0..310`.
- Close X: 40x40 at (24,24)-(64,64). Game icon 200x200 at (200,112)-(400,312), 8 px
  radius. Title 28 px bold at (424,180); maturity/tagline 14/15 px below.
- Play button 240x56 at (420,264)-(660,320), 8 px radius, fill `#335FFF`, white play
  triangle + 15 px "Play". Invite and more circles 56x56 follow at approximately
  (674,264) and (742,264).
- Stats/actions row at `y = 344..380`, 32 px chips with 16 px icons and 13 px labels:
  91% (200..298), 784K active (318..448), Notify (456..538), Favorite (546..650), Share
  (658..746), Report (754..842).
- Media carousel 848x469 at (200,384)-(1048,853), 8 px radius; 32x32 expand button near
  (1000,400); page dots ~6 px at y=840; right arrow 32x32 at (1000,600). The carousel
  has four pages.
- Events: 18 px bold heading at (200,885); event card 414x300 at (200,917)-(614,1217);
  414x200 image; footer; "Notify Me" 390x32 at (212,1160)-(602,1192), 6 px radius.
- Description: 18 px bold heading at (200,1276); 14 px body below.
- Scrolled details (09): sticky header 80 px tall at y=0..80, dark translucent bar; X
  40 px at (24,24); Play 240x56 at (72,12)-(312,68); invite/more 56 px circles at
  (324,12)/(386,12); game icon 56x56 at (562,12)-(618,68); title 15 px at (630,32). The
  media carousel scrolls under it. Events at y=310; Description at y=760; Store at
  y=1155 with 140x140 store items at x=200/348 and 140x32 price pills.
- Information rows (10): 18 px heading at (200,296); rows 46 px tall, 848 wide, 1 px
  hairlines, 14 px labels left and values right: Visits 13B; Content Maturity Minimal;
  Developer "and Collect Rare Pets"; Server Size 7; Genre Simulation; Subgenre Tycoon;
  Created 7/25/2026; Updated 12/11/2026; Voice Chat Supported; Camera Supported; Store;
  Badges; Servers. "People Also Join" at y=1076 with 140x140 cards at x=200, 355, 510,
  665, 820, 975; the sixth is clipped by the right edge.
- Touch details (94) is the same component tree with a 24 px upward shift in the hero:
  X 40 px at (28,28); icon 200 px at (200,88); Play 240x60 at (420,216)-(660,276);
  invite/more 56 px at y=216; stats row y=300..336; media 848x469 at (200,368);
  Events at (200,868); Description at (200,1268). The larger Play height (60 vs 56) is
  the only component-size difference.

### 4.4 Loading overlay (12, 13, 113)

- Full-screen overlay, no top bar. Page background is the game's art scaled/blurred and
  darkened, with a vignette.
- Dark band 1200x172 at (24,580)-(1224,752), 8 px radius, translucent black
  (composite; the art remains visible). Centered 200x200 game icon at
  (524,478)-(724,678), 12 px radius, overlapping the band top.
- Title 19 px bold at y=696 (inside the band); subtitle 15 px at y=724 with a 16 px blue
  verified badge; both centered. "Joining server" 11 px at y=1304 (bottom center).
- No spinner, progress bar or percentage is drawn. The layout is unchanged at +2 s (12)
  and +5 s (13); the join completed by +9 s (14).

### 4.5 In-game top bar and hotbar (114, 118, 63)

- The top bar is not a solid strip: it is a set of floating controls over the world, with
  a 60 px inset. The topmost game pixels start behind it.
- Logo button 50x50 at (15,9)-(65,59), 12 px radius, near-black fill, white square/diamond
  glyph.
- Grouped pill 130x44 at (70,14)-(200,58), 22 px radius, translucent dark fill. Three
  24 px glyphs at centers (92,36) hamburger, (132,36) chat, (174,36) friends/party chat;
  the chat icon carries a red "1" badge 16 px at (158,14).
- Backpack button 48x48 at (203,11)-(251,59), 24 px radius. In every in-game capture the
  player had tools, and the button was bright blue with a white bag glyph and a small
  white "1" badge at (238,12). The gear button is 48x48 at (254,11)-(302,59), dark fill,
  white gear glyph. The backpack button is hidden during the leave confirmation (116).
- Collapsed chat state: only the header "Unlock chat with an age check." at 13 px
  (12,75) and system messages at 12 px starting y=97, painted directly over the world.
  There is no panel background in this state.
- Expanded chat (118): 476x336 at (8,60)-(484,396), 12 px radius, dark translucent
  fill; header 13 px at (20,75); log lines 12 px with colored player/system names starting
  at y=90; "Unlock chat" button 452x35 at (16,351)-(468,386), 8 px radius, fill
  `#335FFF`, 13 px label. The panel is left-anchored below the top bar.
- No health bar, health label or damage state was visible in any in-game capture. The
  top bar has no health element in this build. See "Gaps".
- Hotbar (2 slots): 50x50 slots at approximately (576,1262)-(626,1312) and
  (634,1262)-(684,1312), 8 px gap, centered at x=630; bottom margin 6 px. Slot numbers
  11 px at the top-left; tool icons 24 px. The selected slot grows to 64x64 and gains a
  2 px white border (observed slot 1 in 63/118); slot 2 shows a small stacked-item count
  ("x3") badge. The hotbar has no background bar.
- Expanded hotbar (53): ten 50x50 slots with 8 px gaps, total 572 px at
  `x = 338..910`, `y = 1290..1340`; slots 1 and 2 hold tools, 3-0 are empty. The place's
  own inventory sheet covers the lower left; no separate Roblox backpack grid was
  rendered.

### 4.6 Escape-menu sheet (115, 99)

- Sheet: full width 1248, top y=103, bottom y=1180 (height 1077), translucent dark fill;
  the game and its HUD remain faintly visible through it. The top bar stays above the
  sheet. Between the top bar (y=60) and the sheet top (y=103) the world is visible, giving
  a 43 px gap.
- Tab bar: y=103..160 (57 px). Five equal 248 px tabs, centers x=125 (People), 373
  (Settings), 622 (Gallery), 868 (Report), 1113 (Help). 18 px glyphs at y=115..133;
  15 px labels at y=140..154; selected tab has a 2 px white underline at y=158..160.
- Content column 984 wide, centered `x = 125..1109`. "Join or Invite" button 984x48 at
  (125,176)-(1109,224), 8 px radius, translucent light fill, 24 px icon + 15 px label.
- "In this server" 13 px bold at (125,252). List/grid view toggle: two 32x32 buttons at
  (1150,238)-(1182,270) and (1190,238)-(1222,270); the list view is the light/selected
  one in 115.
- Player rows 120 px tall, 984 wide: 48 px avatar at x=125; name 15 px bold at x=189;
  @username 11 px muted; action buttons 40x40 at x=105, 158, 211, 264 (add friend,
  report, block, invite). The local player's row has one 40x40 "+" button at x=105.
  Rows use a `#202227` surface with 1 px separators. The list viewport ends at y=983;
  with six players the sixth row is clipped there and the sheet below (983..1180) is
  empty. The People list did not visibly scroll in our run.
- Action bar: y=1180..1225 (45 px). Three buttons: Leave 20..415 (395 px), Respawn
  425..820 (395 px), Resume 825..1231 (406 px), 8 px radius. Leave/Respawn are
  translucent dark (composite `#2E3824` over the green world) with a 1 px light border;
  Resume is dark blue (composite `#223A6A`) with a 2 px white border and white text.
  Keycaps 26x26 at x=196 ("L"), 596 ("R"), 990 ("esc"); labels 17 px. The bar floats over
  the game; the hotbar and game HUD are visible below y=1225.
- Hit targets: clicking Resume at (1000,1200) closed the sheet; clicking Leave at
  (217,1200) opened the leave confirmation; clicking Don't Leave at (735,398) returned to
  the sheet. Clicks at y=1255 (below the bar) did nothing; the bar's true height is 45 px
  at 1180..1225.
- Touch mode (99) uses the same sheet/tab/action-bar geometry; the list is full-height
  and six rows are visible.

### 4.7 Menu content tabs

- **Settings (29, 39).** Content spans approximately x=44..1224 (labels left at x=44,
  controls right-aligned near x=1204-1224), unlike the 984 px centered column used by
  People/Report. Section headings 13 px bold/muted; rows 72 px tall; labels 15 px; values 13 px muted; chevrons 16 px; toggles 40x24;
  segmented sliders 10 steps (text size uses 5). Observed order:
  - Audio: Volume slider (10 steps), Output Device "Default (Android audio output)".
  - Chat & Language: Automatic Translations On; Game Language "Angličtina (Spojené
    státy) (Original)" with chevron; Give Translation Feedback button; Automatic Chat
    Translation On; Chat Translation Language English; Option to View Untranslated
    Message Off; In-game friends chat notifications On.
  - Display & Graphics: Fullscreen On; Background transparency 10 steps
    (Transparent/Opaque); Text size 5 steps; Performance Stats Off (On at join);
    MicroProfiler Off; Graphics Mode Manual; Graphics Quality 10 steps; Haptics On.
  - View & Controls (partly visible): Camera Mode Default; Camera Inverted Off;
    Camera Sensitivity 50% slider.
  The sheet does not clip its content: rows below the sheet edge are painted over the
  world. Wheel scrolling moved from Audio to Display & Graphics; while the Maximum Frame
  Rate dropdown/tooltip was open it swallowed wheel events. The Maximum Frame Rate value
  was "Choose One" and became "Default (60 FPS)" when selected.
- **Gallery (30).** Full-width content with 24 px margins. "Video" heading 18 px at
  (32,190); body 13 px at (32,212) explaining that starting a recording closes the menu;
  "Record Video" 232x40 at (990,181)-(1222,221), 8 px radius, 1 px outline. Empty gallery
  panel 1200x912 at (24,244)-(1224,1156), 12 px radius, opaque dark; centered two-line
  placeholder at (624,712): "Nothing here... yet. Take your first captures then return to
  review, and share with your friends." No capture/record was performed.
- **Report (31).** Centered heading "What do you want to report?" 20 px at y=185;
  three ~460 px rows centered at x≈400..860, 72 px tall: Text chat; Someone playing
  (subtitle "Their username, avatar, or behavior"); The game or experience (subtitle
  "Objects, sounds, or the whole experience"); 24 px icons and chevrons; a centered
  footer link "Report illegal content or content harmful to children" at y≈452; info
  "i" 24 px at the top-right (1200,196). Nothing was reported.
- **Help (32).** Three columns at x=25..419, 435..820, 826..1220; section headings 13 px;
  rows 41 px; labels 13 px, key values right-aligned. Contents:
  - Avatar controls: Move forward W/Up arrow; Move backward S/Down arrow; Move left
    A/Left arrow; Move right D/Right arrow; Jump Space.
  - Camera movement: Rotate Right mouse button; Zoom in/out Mouse wheel; Zoom in I; Zoom
    out O.
  - Accessories: Equip/unequip tools 1, 2, 3...; Drop tool Backspace; Use tool Left mouse
    button.
  - Menu items: Roblox menu Esc; Backpack Backquote; Leaderboard Tab; Chat Slash.
  - Miscellaneous: UI selection toggle BackSlash; Screenshot Alt + One; Record video F12;
    Dev console F9; Mouse lock Shift; Graphics level F10; Fullscreen F11; Perf. stats
    Ctrl + Shift + F7.
  - Footer at y=1302: Client Version 2.748.1527 (769d4c); Server Version
    0.750.0.7502040/x86_64 (088616); Server Channel production; Place Version 872;
    Client CoreScript Version 80471914653504.18330.
- **Hamburger dropdown (64).** 394x554 at (20,64)-(414,618), 12 px radius, translucent
  near-black. 56 px rows with 24 px icons and 17 px labels: Friends chat; Shop (New
  badge); Self View; Switch avatar; Music; Captures; Report; Leaderboard; Emotes;
  Respawn. Selecting Leaderboard opened the top-right stat board; the dropdown closed.
- **Leaderboard/stat board (72).** 308x195 at (928,60)-(1236,255), 8 px radius,
  translucent black, 1 px border. Header "People" 11 px at (952,86); columns Money/s and
  Speed right-aligned; 4 rows 37 px; close X 14 px at (937,73); 4 px scrollbar at the
  right edge. The green bar visible behind at y~150 is the place's world UI, not the
  panel.
- **Age-check modal (70).** approx 448x422 at (402,438)-(850,860), 16 px radius, fill
  `#191A1F`, 1 px border. X 16 px at (834,507). Illustration ~170x140 at (520,480):
  outlined shield/chat cards. Title 22 px bold, two lines: "Let's check your age so you
  can use chat". Body 13 px: "This helps you chat safely. It only takes a moment."
  Continue 440x40 at (404,801)-(843,840), 8 px radius, `#335FFF`. Scrim over the game.
- **Leave confirmation (116).** Full-screen dim scrim; no panel surface. Prompt
  "Are you sure you want to leave the game?" 22 px centered at y~272. Buttons 52 px tall
  at y=372..424: Leave 210x52 at (410,372)-(620,424), fill `#1A2F75`, white 15 px text,
  2 px white outline (focused); Don't Leave 200x52 at (635,372)-(835,424), fill
  `#0E1017`, 1 px white border. The top bar remains visible; the backpack button is
  hidden; the hotbar and game HUD remain visible but dimmed.
- **Notification toast (14).** 200x76 at (1044,1150)-(1244,1226), small 4 px corners,
  translucent near-black (composite dark green over the world). 48 px medal icon at
  (1060,1164); title "Badge Awarded" 16 px bold at (1108,1164); 12.5 px body, three lines
  at (1108,1188). No accent border. The toast is bottom-right and does not cover the
  hotbar.
- **Performance Stats strip (14).** 1248x32 at y=63..95, full-width translucent dark
  strip with six segments: Mem 1771 MB, CPU 0.8 ms, GPU 4.6 ms, Sent 0.1 KB/s,
  Recv 0.6 KB/s, NetworkPing 78 ms. It pushes the chat panel and inset down by ~42 px
  (chat top 102 instead of 60). Toggled by Settings -> Performance Stats; disabled after
  the first in-game capture.

## 5. Type, colour and shape observations

These are observed composite sRGB values from the captures, not Roblox brand tokens.
Many chrome surfaces are translucent, so their on-screen colour depends on the world
behind them; only the modal and page backgrounds are effectively flat.

| Role | Observed | Source |
|:--|:--|:--|
| LuaApp page background | `#121215` | 01, 91, 111 |
| Avatar-pane stage | `#303138` | 01, 91 |
| Menu row surface | `#202227` | 115 |
| Menu tab-bar surface (composite) | `#21282B` | 115 |
| Age-modal surface | `#191A1F` | 70 |
| Hamburger menu surface | `#111216` | 64 |
| Primary blue | `#335FFF` | 08 Play, 70 Continue, 118 Unlock |
| Menu Resume blue (composite) | `#223A6A` | 115 |
| Leave-confirmation Leave blue | `#1A2F75` | 116 |
| Leave-confirmation Don't Leave | `#0E1017` | 116 |
| Primary text | `#F7F7F8` | 08, 32 |
| Action-bar text | `#DCDDDC` | 115 |
| Online dot | `#37C07E` | 111 |
| Chat panel (over tan wall) | `#4B3B2E` composite | 118 |
| Leave/Respawn action fill (over green) | `#2E3824` composite | 115 |

Type scale observed (Builder Sans / Builder Extended; keycaps use Builder Mono):

| Size | Uses |
|:--|:--|
| 11 px | nav labels, @usernames, ratings, loading "Joining server", leaderboard header, footer |
| 12 px | chat system lines, toast body |
| 13 px | body text, settings values, Help rows, chat header, age body, report rows |
| 14 px | information row labels, maturity meta |
| 15 px | menu tabs, player names, settings row labels, button labels, loading subtitle |
| 16 px | toast title, touch tab labels |
| 17 px | hamburger labels, action-bar labels |
| 18 px | section headings (Events, Description, Gallery, Information) |
| 20 px | LuaApp page titles (Charts, Report) |
| 22 px | age-modal title, leave prompt |
| 24 px | touch home wordmark (glyph height) |
| 26-28 px | game-details title |

Shape and spacing: radii 4 px (toast/chips), 8 px (buttons, cards, media, panels), 12 px
(chat, hamburger, logo), 16 px (age modal), 22/24 px (pills/circles). Spacing uses a
4/8/12/16/24/32 rhythm. Row heights: 41 px (Help), 46 px (Information), 56 px
(hamburger), 72 px (settings), 120 px (People). Bars: top bar 60 px, menu tab bar 57 px,
action bar 45 px, touch bottom nav 61 px. Controls: 32 px (view toggle, small chips),
40 px (row action, Unlock), 48 px (join/invite), 50 px (hotbar), 52/56 px (primary
buttons), 64 px (friends, selected hotbar). Hairlines are 1 px; focus/selection borders
are 2 px; segmented sliders use 10 steps.

The client package ships BuilderSans (Regular/Medium/Bold), BuilderExtended,
BuilderMono and BuilderIcons; the rendered shapes are consistent with Builder Sans for
labels/body and BuilderIcons for the chrome glyphs. The keycap glyphs are consistent
with a mono/tabular face (Builder Mono is shipped), though the exact face per component
was not inspected. The LuaApp
wordmark is an image/logo asset and must not be copied. No WebView surface was captured,
so a possible Roboto fallback there is unobserved.

## 6. Behaviour

- **Launch and login.** The client resumed the existing session without a login prompt.
  If a login prompt appears, stop: do not enter credentials. The Home feed, Continue,
  Charts and details pages load over the network; search did not work in this run (see
  Gaps).
- **LuaApp navigation.** Left rail (mouse) or bottom nav (touch) switches Home, Charts,
  Avatar and Chat. Clicking a tile opens the details page; the back/X button returns.
  Charts uses a 4-column feed; Home uses 2 large cards. Tabs in the top bar switch
  For you / Plus New.
- **Joining.** Play on the details page enters a joining state on the sticky header,
  then the full-screen loading overlay, then the in-game view. The loading overlay has no
  spinner/progress and was stable at +2 s and +5 s; the join completed by +9 s.
- **Top bar.** Logo toggles the Roblox menu. The grouped pill opens the hamburger
  dropdown, toggles the locked chat panel, or opens the age check (friends/party chat
  icon). Backpack expands the hotbar / opens the place inventory; gear opens settings
  (not independently exercised because an age modal was open at the time). All controls
  show a hand cursor on hover.
- **Escape menu.** Escape opened the menu from the game. A second Escape did **not**
  close it in our runs; the top-bar logo toggle and the Resume button did. Menu tabs
  switch by click; the selected tab has a white underline. People, Settings, Gallery,
  Report and Help are the five tabs. The sheet is translucent and the world shows
  through.
- **Leave flow.** Leave opens the confirmation; Don't Leave returns to the sheet. The
  Leave button was focused (white outline) but was not pressed. The top bar stays
  visible; the backpack button disappears; the game dims.
- **Chat.** The chat icon toggles between the collapsed text-only header and the expanded
  dark panel. This account is age-gated: the panel contains system messages but no text
  input, only a blue "Unlock chat" button. The friends/party icon opens the age-check
  modal. No typing or message send was possible; no age check or credentials were
  submitted. The Help keybind says "Chat Slash", but pressing "/" with chat closed did
  not open the panel; the top-bar chat icon did.
- **Player list / leaderboard.** The Help keybind says "Leaderboard Tab", but Tab did
  nothing (menu open or closed). The People tab shows the server roster (Join or Invite,
  view toggle, rows with add/report/block/invite). The hamburger menu's Leaderboard item
  opens the in-experience stat board at the top right. These are distinct components.
- **Backpack / tools.** The Help keybind says "Backpack Backquote", but backquote did
  nothing. The top-bar backpack icon expanded the hotbar from 2 to 10 slots and opened
  the place's own inventory sheet. Clicking hotbar slot 1 equipped the stick and
  highlighted the slot; number keys were not observed to equip (one attempt occurred
  while the place's inventory was open). Tool use is left mouse; right mouse rotates the
  camera.
- **Movement / camera.** Holding W for about 1.2 s moved the character forward; the
  camera followed. Right-drag orbits the camera. Holding Shift and moving the pointer
  changed the cursor to a small circular reticle but did not rotate the camera in our
  run. Wheel scroll worked in LuaApp lists and the settings page; it was swallowed by an
  open dropdown/tooltip. F9/F10/F11/F12 and Alt+1 were not tested.
- **Focus and input.** Keyboard focus followed the client window; XTest key events
  reached the engine (Escape, W, Shift). The client's own cursor glyph is drawn by the
  app, not the compositor. Clicking a tab/button gives the expected hover/press state;
  the bottom action bar only responds at its real 45 px height (y=1180..1225).
- **Resize.** The CoreGui uses fixed pixel sizes and anchors, not a scale factor. At
  900 px the top bar stays left-anchored at the same pixel x, the hotbar re-centers, the
  game HUD reflows, and the chat panel became 360 px wide and expanded. At 1600 px the
  top bar stays put, the hotbar centers at 800, extra world is visible, and the chat
  shows only its collapsed text; after restoring to 1256 px the chat stayed collapsed.
  We did not resize the LuaApp home; the mouse and touch home differences above are
  input-mode differences, not width breakpoints.
- **Window close.** Closing the Sober window exits the client cleanly (Sober log
  `clean_exit_success`) without an in-client leave confirmation.

## 7. Timed transitions observed

| t | Event | Evidence |
|:--|:--|:--|
| 0 | Play clicked on details | 08 |
| +0.7 s | Details page with joining/pressed Play state | 11 |
| +1.2 s | Full-screen loading overlay | 113 |
| +2 s | Loading overlay, unchanged | 12 |
| +5 s | Loading overlay, unchanged; no spinner/progress | 13 |
| +9 s | In-game first frame with toast and stats strip | 14 |
| later | Menu, settings, chat, resize, leave confirmation | 115, 29/39, 118, 84-86, 116 |

The overlay and menu transitions were not frame-sampled; the captures show end states
fully drawn by +0.7..+0.9 s. The toast was present at the first in-game frame and gone by
a later menu capture tens of seconds later; its lifetime and fade were not measured.

## 8. Gaps and open questions

- **Health bar / damage.** No Roblox health bar or damage state was visible. The place
  is a safe zone; we did not force a respawn or enter combat. The 2026 Android top bar has
  no health element. A dedicated damage capture (or a direct CoreGui Health test against
  the Windows build) is still needed.
- **Chat typing/sent.** Blocked by the account's age gate. Only the locked panel, the
  Unlock button and the age-check modal were captured. No message was sent; no age
  verification or credentials were entered.
- **Leave completion.** The confirmation and Don't Leave path are captured. The actual
  Leave action and the post-leave home/loading state were not captured (we did not want
  to discard the session).
- **Traditional Tab leaderboard.** The Help keybind exists, but Tab did nothing in this
  build/input mode. The People tab and the in-experience stat board are captured; the
  traditional keyboard Tab overlay may be Windows-only or broken here.
- **Search / webviews.** The LuaApp search icon did not respond. A neighbouring icon
  opened a separate X11 `sober_services` window titled "Buy Robux"; it was closed
  immediately without purchase and not captured. Search and webview surfaces remain
  uncaptured.
- **Settings lower content.** Only Audio, Chat & Language, Display & Graphics and the
  start of View & Controls were reached. The sheet does not clip its content, so lower
  rows paint over the world; the list may continue below the viewport. Network, privacy,
  account and notification pages (if any) were not captured. The in-game Performance
  Stats setting was left Off after the capture run (initial On); Maximum Frame Rate is
  now Default (60 FPS) instead of the unset "Choose One".
- **Animations.** No frame-by-frame capture of menu, chat, toast or camera animations;
  only end states and the +2/+5 s loading frames. The exact durations of the toast and
  of the sheet transitions are unknown.
- **LuaApp resize.** Only the in-game window was resized. The LuaApp home/Details
  breakpoints at 900/1600 were not tested.
- **Gamepad.** No physical gamepad was present. The action bar shows L/R/esc gamepad
  hints; mouse clicks at the correct y worked. Gamepad navigation and the true gamepad
  leave path were not tested.
- **Build difference.** Everything here is the Android 2.748.1527 runtime under Sober,
  not the pinned Windows 0.750.0.7502041 build. Components and hit-target sizes can
  differ on Windows; verify before treating a measurement as the Windows target.

## 9. Reproducing the captures

1. Install/launch Sober 1.8.0 in a niri Wayland session with XWayland. The default
   1248-wide tile produced the 1248x1331 client area. `flatpak run org.vinegarhq.Sober`.
2. Resolve the X11 window: search the root tree for `WM_CLASS` `sober` (the client area);
   the title-bar frame and the `sober_services` webview windows are separate.
3. Screenshot with `import -window <id> rbx-reference/<name>.png`. The `import` capture
   excludes the niri title bar and other windows.
4. Drive input with python-xlib XTest: warp relative to the client window, press/release
   button 1 or 3, wheel 4/5, press/release keys. Clicking Resume/Leave requires
   y=1200 inside the 45 px action bar.
5. For resize tests, focus the Sober window and run
   `niri msg action set-column-width 900|1600|1256`, then capture.
6. Use `niri msg action close-window` to exit. Restore the Sober config (in particular
   `touch_mode`) if it was changed. Do not enter credentials, do not press age-check
   Continue, and do not purchase or post.
7. Keep the outputs in the git-ignored `rbx-reference/`; never add them to git.

## 10. Clean-room note

These captures and measurements describe observable behaviour for comparison. They are
not a source of Roblox code, assets, fonts, palettes or design tokens. rustblox's own
fallback chrome remains the independent design in `docs/spec/ui-design.md`; do not copy
Roblox's trade dress, icons, logos, exact palette or component measurements from this
reference into our UI.
