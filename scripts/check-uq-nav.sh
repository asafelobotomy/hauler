#!/usr/bin/env bash
# uq-nav 1.0.1
# Every click has a keyboard path: CI fails on a MouseArea or TapHandler that acts on a click
# (onClicked, onTapped, onDoubleClicked, ...) and that the keyboard can't reach. Fix it with
# UqTapArea (Tab reaches it, Return/Space/Enter clicks it, Menu/Shift+F10 right-clicks it), or,
# when something else already gives the keyboard the same action (a list with Keys handlers, a
# control around it), say so on the line above or inside the block:
#
#     // uq-nav: Return on the list opens the row (FileList.qml Keys.onReturnPressed)
#     MouseArea { onClicked: open(index) }
#
# Usage: scripts/check-uq-nav.sh [DIR|FILE ...]   (default: every tracked *.qml)
#        scripts/check-uq-nav.sh --count [...]     (print a total, never fail)
# Left out: tests/ and fixtures/ (unless named), and vendored kits (a "// uq-<kit> X.Y.Z" first line).
set -eu
count=0
if [ "${1:-}" = "--count" ]; then count=1; shift; fi

if [ $# -eq 0 ]; then
    # A CI container's checkout belongs to another user; git would refuse to list it.
    tracked=$(git -c safe.directory='*' ls-files '*.qml') && [ -n "$tracked" ] \
        || { echo "check-uq-nav: git lists no QML files here, so nothing was checked" >&2; exit 2; }
fi

files() {
    if [ $# -eq 0 ]; then
        printf '%s\n' "$tracked" | grep -vE '(^|/)(tests?|fixtures)/'
    else
        for p in "$@"; do
            if [ -d "$p" ]; then find "$p" -name '*.qml' -type f; else echo "$p"; fi
        done
    fi | sort -u
}

found=0
while IFS= read -r f; do
    [ -f "$f" ] || continue
    head -n 1 "$f" | grep -qE '^// uq-[a-z-]+ [0-9]+\.[0-9]+\.[0-9]+' && continue
    out=$(awk -v file="$f" '
        function strip(s) { sub(/\/\/.*$/, "", s); gsub(/"([^"\\]|\\.)*"/, "\"\"", s); return s }
        {
            line = $0
            code = strip(line)
            if (inblk) {
                if (line ~ /uq-nav:/) ok = 1
                if (depth == 1 && code ~ /^[ \t]*on(Clicked|Tapped|SingleTapped|DoubleClicked|DoubleTapped|LongPressed|PressAndHold)[ \t]*:/) acts = 1
                if (depth == 1 && code ~ /acceptedButtons[ \t]*:[ \t]*Qt\.NoButton/) none = 1
                n = gsub(/\{/, "{", code); m = gsub(/\}/, "}", code)
                depth += n - m
                if (depth <= 0) {
                    if (acts && !ok && !none) printf "%s:%d: %s acts on a click with no keyboard path\n", file, start, kind
                    inblk = 0
                }
                prev2 = prev1; prev1 = line
                next
            }
            if (code ~ /(^|[^A-Za-z0-9_.])(MouseArea|TapHandler)[ \t]*\{/) {
                kind = (code ~ /MouseArea/) ? "MouseArea" : "TapHandler"
                inblk = 1; start = NR; acts = 0; none = 0
                ok = (prev1 ~ /uq-nav:/ || prev2 ~ /uq-nav:/ || line ~ /uq-nav:/)
                after = code; sub(/^.*(MouseArea|TapHandler)[ \t]*/, "", after)
                if (after ~ /on(Clicked|Tapped|DoubleClicked|DoubleTapped)[ \t]*:/) acts = 1
                if (after ~ /acceptedButtons[ \t]*:[ \t]*Qt\.NoButton/) none = 1
                n = gsub(/\{/, "{", after); m = gsub(/\}/, "}", after)
                depth = n - m
                if (depth <= 0) {
                    if (acts && !ok && !none) printf "%s:%d: %s acts on a click with no keyboard path\n", file, start, kind
                    inblk = 0
                }
            }
            prev2 = prev1; prev1 = line
        }' "$f")
    if [ -n "$out" ]; then
        printf '%s\n' "$out"
        found=$((found + $(printf '%s\n' "$out" | wc -l)))
    fi
done < <(files "$@")

if [ "$count" = 1 ]; then
    echo "check-uq-nav: $found click target(s) with no keyboard path"
    exit 0
fi
if [ "$found" -gt 0 ]; then
    echo "check-uq-nav: $found click target(s) with no keyboard path. Use UqTapArea, or add '// uq-nav: <what gives the keyboard this action>' above the block." >&2
    exit 1
fi
echo "check-uq-nav: every click has a keyboard path"
