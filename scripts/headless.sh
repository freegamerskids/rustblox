#!/usr/bin/env bash
# Render the real client offscreen and capture the core UI reacting to input.
#
# Usage: scripts/headless.sh [place.rbxlx] [output-dir]
#
# The default output directory is target/headless; the script writes
# escape.png, players.png and chat.png there. It never creates a window and
# unsets DISPLAY/WAYLAND_DISPLAY so a desktop session cannot be touched.
set -euo pipefail
cd "$(dirname "$0")/.."

PLACE="${1:-/tmp/demo.rbxlx}"
OUT_DIR="${2:-target/headless}"
SIZE="${HEADLESS_SIZE:-1280x720}"

if [ ! -f "$PLACE" ]; then
    echo "error: place file not found: $PLACE" >&2
    exit 1
fi
if [ -n "${PLAYER_BIN:-}" ]; then
    PLAYER="$PLAYER_BIN"
else
    cargo build -q -p player
    PLAYER="target/debug/player"
fi

mkdir -p "$OUT_DIR"

run_headless() {
    local script="$1"
    shift
    env -u DISPLAY -u WAYLAND_DISPLAY "$PLAYER" play "$PLACE" \
        --headless --size "$SIZE" --mute \
        --input-script "$script" \
        --capture-on-input-mark --capture-dir "$OUT_DIR" "$@"
}

# Example 1: Escape opens the core menu.
cat > "$OUT_DIR/escape.input" <<'EOF'
# Wait for the core UI to boot, then open the escape menu.
300ms key Escape press
400ms mark escape
EOF

# Example 2: Tab opens the player list.
cat > "$OUT_DIR/players.input" <<'EOF'
# Wait for the core UI to boot, then hold Tab across a frame.
300ms key Tab press
400ms mark players
EOF

# Example 3: Slash focuses chat, then text reaches the TextBox.
cat > "$OUT_DIR/chat.input" <<'EOF'
# Slash opens chat and captures the input TextBox; the text event is an IME
# commit, the same translation the window path uses.
300ms key Slash press
400ms text "hello from the headless harness"
500ms mark chat
EOF

echo "rendering $PLACE at $SIZE into $OUT_DIR"
run_headless "$OUT_DIR/escape.input"
run_headless "$OUT_DIR/players.input"
run_headless "$OUT_DIR/chat.input"
echo "wrote $OUT_DIR/escape.png, $OUT_DIR/players.png and $OUT_DIR/chat.png"
