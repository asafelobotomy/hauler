use super::*;

fn args(s: &str) -> Vec<String> {
    s.split(' ').map(|w| if w == "''" { String::new() } else { w.to_owned() }).collect()
}

#[test]
fn pacman_and_makepkg_lines_are_taken() {
    // pacman.conf's documented XferCommand, and makepkg.conf's DLAGENTS for https.
    let p = plan(&args("-L -C - -f -o /var/cache/pacman/pkg/a.pkg.tar.zst.part https://mirror.example/a.pkg.tar.zst"))
        .unwrap();
    assert_eq!(p.to, PathBuf::from("/var/cache/pacman/pkg/a.pkg.tar.zst.part"));
    assert_eq!(p.url, "https://mirror.example/a.pkg.tar.zst");
    let p = plan(&args("-qgb '' -fLC - --retry 3 --retry-delay 3 -o src.tar.gz.part https://h.example/src.tar.gz"))
        .unwrap();
    assert_eq!(p.to, PathBuf::from("src.tar.gz.part"));
    assert!(p.headers.is_empty() && !p.quiet);
    // ...as makepkg really passes it: split on spaces, so `-b ""` keeps its quote marks.
    let real = "--retry 3 -qgb \"\" -fLC - -o s.part https://h.example/s";
    assert_eq!(plan(&args(real)).unwrap().to, PathBuf::from("s.part"));
}

#[test]
fn bindle_and_noti_fi_lines_are_taken() {
    let p = plan(&args("-fL --retry 3 --proto =https --tlsv1.2 -o /tmp/x/app.AppImage https://github.com/o/r/releases/download/v1/app.AppImage")).unwrap();
    assert_eq!(p.to, PathBuf::from("/tmp/x/app.AppImage"));
    assert!(p.https_only);
    let p = plan(&args("--fail --silent --show-error --location --proto =https --proto-redir =https --max-time 60 -o f https://a.example/f")).unwrap();
    assert!(p.quiet && p.https_only);
}

#[test]
fn headers_glued_values_and_remote_names() {
    let p = plan(&args("-sSL -H Accept:application/octet-stream -A ua/1 -oout.bin https://a.example/x")).unwrap();
    assert_eq!(p.to, PathBuf::from("out.bin"));
    assert_eq!(p.headers, [("Accept".into(), "application/octet-stream".into()), ("User-Agent".into(), "ua/1".into())]);
    let p = plan(&args("-O --output-dir /tmp/d https://a.example/path/file.iso?sig=1")).unwrap();
    assert_eq!(p.to, PathBuf::from("/tmp/d/file.iso"));
    assert_eq!(plan(&args("--output=o https://a.example/x")).unwrap().to, PathBuf::from("o"));
}

#[test]
fn everything_else_goes_to_curl() {
    for line in [
        "https://a.example/api",                        // to stdout
        "-o - https://a.example/x",                     // to stdout
        "-o a https://a.example/x https://a.example/y", // two URLs
        "-d x=1 -o a https://a.example/x",              // a body
        "-X POST -o a https://a.example/x",             // another method
        "-k -o a https://a.example/x",                  // no certificate check
        "-C 100 -o a https://a.example/x",              // an offset hauler doesn't take
        "-o a ftp://a.example/x",                       // not http
        "-b cookies.txt -o a https://a.example/x",      // a cookie file
        "--proto =https -o a http://a.example/x",       // https only, and it isn't
        "-u me:pw -o a https://a.example/x",            // credentials
    ] {
        assert_eq!(plan(&args(line)), None, "{line}");
    }
}
