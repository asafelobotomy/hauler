//! Other addresses for the same file: each is probed, and the ones that serve the same file
//! with ranges share the segments with the main address.

use futures_util::future::join_all;
use reqwest::Client;
use reqwest::header::HeaderMap;
use tracing::{info, warn};

use super::{Options, headers_for, require_https};
use crate::probe::{self, Probe};

/// One address segments are fetched from.
#[derive(Clone, Debug)]
pub(super) struct Source {
    pub url: String,
    pub headers: HeaderMap,
    /// Sent in `If-Range`: this address's own, since mirrors rarely share ETags.
    pub validator: Option<String>,
}

/// The main address first, then each mirror that serves the same file: the same size and,
/// when both send one, the same ETag, with ranges. The others are left out, with a warning.
pub(super) async fn sources(client: &Client, opts: &Options, url: &str, main: &Probe) -> Vec<Source> {
    let first = Source {
        url: main.final_url.clone(),
        headers: opts.headers.clone(),
        validator: main.validator().map(str::to_owned),
    };
    let checks = opts.mirrors.iter().filter(|m| m.as_str() != url).map(|m| async move {
        if opts.https_only && require_https(m).is_err() {
            return Err(format!("{m} is not https"));
        }
        // Cookies and logins go only to the origin they were given for.
        let headers = headers_for(url, m, &opts.headers);
        let p = probe::probe(client, m, &headers).await.map_err(|e| format!("{m}: {e}"))?;
        let same_etag = main.etag.as_deref().zip(p.etag.as_deref()).is_none_or(|(a, b)| a == b);
        if !p.ranges || p.size != main.size || !same_etag {
            return Err(format!("{m} serves another file or no ranges"));
        }
        if opts.https_only && require_https(&p.final_url).is_err() {
            return Err(format!("{m} redirects to plain http"));
        }
        let headers = headers_for(url, &p.final_url, &opts.headers);
        Ok(Source { validator: p.validator().map(str::to_owned), url: p.final_url, headers })
    });
    let mut all = vec![first];
    for r in join_all(checks).await {
        match r {
            Ok(s) => all.push(s),
            Err(why) => warn!("[HAULER-011] mirror left out: {why}"),
        }
    }
    if all.len() > 1 {
        info!("downloading from {} addresses", all.len());
    }
    all
}
