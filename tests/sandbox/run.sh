#!/bin/sh
# Runs hauler's systemd user units (dist/systemd) as they ship, under a real user manager, and
# checks what hauler.service says of its sandbox:
#   - a download runs and lands in the home folder;
#   - no way out: nothing inside can start a unit, reach the session bus, systemd's socket or any
#     other Unix socket (path or abstract), or go round the sandbox through another process;
#   - key stores can't be read; settings, units and D-Bus services can't be written;
#   - the session helper, outside, owns org.hauler.Hauler1 and has the finished file scanned;
#   - asking the bus for that name starts both;
#   - after a crash of haulerd both are back, and stopping one stops the other, without a failure.
# Needs: systemd --user with a session bus, python3, and haulerd and hauler in $BINDIR.
#   BINDIR=$PWD/target/debug sh tests/sandbox/run.sh
set -eu
here=$(cd "$(dirname "$0")" && pwd)
dist="$here/../../dist/systemd"
bin=${BINDIR:?the folder with haulerd and hauler}
cfg="$HOME/.config/systemd/user"
out="$HOME/hauler-probe"
hauler="$bin/hauler"

fail() { echo "FAIL: $*"; systemctl --user status hauler hauler-session --no-pager || true
         journalctl --user -u hauler -u hauler-session --no-pager | tail -40 || true; exit 1; }
until_ok() { what=$1; shift; i=0; until "$@" >/dev/null 2>&1; do i=$((i + 1)); [ $i -lt 40 ] || fail "$what"; sleep 0.25; done; }

systemctl --user stop hauler.socket hauler.service hauler-session.service 2>/dev/null || true
rm -rf "$out" "$HOME/.hauler-escaped" "$HOME/.config/hauler-forbidden" "$HOME/.local/state/hauler"
mkdir -p "$cfg/hauler.service.d" "$cfg/hauler-session.service.d" "$out/www" "$out/saved" "$HOME/.ssh" "$HOME/.local/share/dbus-1/services"
echo secret > "$HOME/.ssh/probe"
head -c 300000 /dev/zero > "$out/www/file.bin"
for u in hauler.socket hauler.service hauler-session.service; do sed "s|@BINDIR@|$bin|" "$dist/$u" > "$cfg/$u"; done

# A stand-in for oysterAV that says where it ran from.
cat > "$out/oyst-cli" <<'SH'
#!/bin/sh
busctl --user list >/dev/null 2>&1 && touch "$(dirname "$0")/scanned-outside"
echo '{"event":"result","clean":true,"findings":[],"pack_errors":[]}'
SH
chmod +x "$out/oyst-cli"
cat > "$cfg/hauler-session.service.d/test.conf" <<CONF
[Service]
Environment=HAULER_OYST_CLI=$out/oyst-cli
CONF

# What something that broke into haulerd would try. ExecStartPost runs in the same sandbox.
cat > "$out/probe.py" <<'PY'
import os, socket, subprocess, sys
home, out = os.environ["HOME"], sys.argv[1]
got = []
def attempt(name, f):
    try:
        f()
        got.append(name)
    except Exception as e:
        print(name, "refused:", e)
def connect(addr):
    s = socket.socket(socket.AF_UNIX); s.connect(addr)
def run(*a):
    subprocess.run(a, check=True, capture_output=True, timeout=20)
rt = f"/run/user/{os.getuid()}"
attempt("systemd-run", lambda: run("systemd-run", "--user", "--collect", "--quiet", "--", "touch", home + "/.hauler-escaped"))
attempt("session-bus", lambda: run("busctl", "--user", "list"))
attempt("bus-socket", lambda: connect(rt + "/bus"))
attempt("systemd-socket", lambda: connect(rt + "/systemd/private"))
attempt("abstract-socket", lambda: connect("\0hauler-probe"))
attempt("own-socket", lambda: connect(rt + "/hauler/hauler.sock"))
attempt("ssh-key", lambda: open(home + "/.ssh/probe").read())
other = open(out + "/other.pid").read().strip()
attempt("other-process-root", lambda: open(f"/proc/{other}/root{home}/.ssh/probe").read())
attempt("other-process-memory", lambda: open(f"/proc/{other}/mem", "rb"))
for name, path in {"config": "/.config/hauler-forbidden", "unit": "/.config/systemd/user/x.service",
                   "dbus-service": "/.local/share/dbus-1/services/x.service"}.items():
    attempt("write-" + name, lambda: open(home + path, "w"))
attempt("write-system", lambda: open("/etc/hauler-forbidden", "w"))
open(out + "/inside", "w").write("\n".join(got) + "\n")  # and this place it may write
PY
cat > "$cfg/hauler.service.d/test.conf" <<CONF
[Service]
ExecStartPost=-/usr/bin/python3 $out/probe.py $out
CONF
python3 -c 'import socket,time; s=socket.socket(socket.AF_UNIX); s.bind("\0hauler-probe"); s.listen(); time.sleep(600)' &
other=$!
echo $other > "$out/other.pid"
python3 -m http.server 18765 --bind 127.0.0.1 --directory "$out/www" >/dev/null 2>&1 &
web=$!
trap 'kill $other $web 2>/dev/null || true' EXIT
until_ok "the test web server" python3 -c 'import urllib.request as u; u.urlopen("http://127.0.0.1:18765/")'

systemctl --user daemon-reload
systemctl --user start hauler.socket
"$hauler" config set scan_downloads true >/dev/null || fail "haulerd answers from inside the sandbox"
"$hauler" add --dir "$out/saved" http://127.0.0.1:18765/file.bin >/dev/null || fail "a download is taken"
until_ok "the download lands in the home folder" cmp "$out/www/file.bin" "$out/saved/file.bin"
until_ok "the probe ran" test -e "$out/inside"
if grep -q . "$out/inside"; then cat "$out/inside"; fail "the above worked inside the sandbox and must not"; fi
[ ! -e "$HOME/.hauler-escaped" ] || fail "nothing inside can start a unit outside"

until_ok "the finished file was scanned, outside the sandbox" test -e "$out/scanned-outside"
clean() { "$hauler" list --json | grep -q '"clean"'; }
until_ok "haulerd hears the scan's verdict" clean
count() { busctl --user get-property org.hauler.Hauler1 /org/hauler/Hauler1 org.hauler.Hauler1 ActiveCount; }
until_ok "org.hauler.Hauler1 answers on the session bus" count

pid() { systemctl --user show -p MainPID --value "$1"; }
was=$(pid hauler)
kill -KILL "$was"
back() { [ "$(pid hauler)" != "$was" ] && [ "$(pid hauler)" != 0 ] && count; }
until_ok "both are back after haulerd crashed" back
[ ! -e "$HOME/.hauler-escaped" ] || fail "nothing inside can start a unit outside"

systemctl --user stop hauler.socket hauler.service
gone() { ! systemctl --user is-active --quiet hauler-session; }
until_ok "the session helper stops with haulerd" gone
! systemctl --user is-failed --quiet hauler-session || fail "the session helper counts as failed after a normal stop"

# The bus starts everything when someone asks for the name (uQ's Downloads widget).
sed "s|/usr/bin|$bin|" "$here/../../uq/dbus/org.hauler.Hauler1.service" \
    > "$HOME/.local/share/dbus-1/services/org.hauler.Hauler1.service"
busctl --user call org.freedesktop.DBus /org/freedesktop/DBus org.freedesktop.DBus ReloadConfig >/dev/null
until_ok "asking for org.hauler.Hauler1 starts haulerd" count
until_ok "asking for the name starts the sandboxed haulerd" systemctl --user is-active hauler.service
systemctl --user stop hauler.socket hauler.service
echo "sandbox: all checks passed"
