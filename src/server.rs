//! The server a location is on, as the user changes it when it cannot be reached: the
//! account, host and port, written `me@box:2222`. A server opened by address has them in
//! its [`Endpoint`]; a remote of rclone.conf has them in its options, which a connection
//! string overrides (`nas,host=box:`), so that the one in rclone.conf stays.

use std::fmt::Write as _;

use serde_json::{Map, Value, json};

use crate::endpoint::{Address, Endpoint, Scheme, authority};
use crate::location::{Destination, Location, remote_colon};
use crate::rclone::Backend;
use crate::rclone::system_ssh::{conn_quote, split_params};

/// The rclone options that say where a server is.
const OPTIONS: [&str; 3] = ["host", "user", "port"];

#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct Server {
    host: String,
    user: String,
    /// Empty for the protocol's own.
    port: String,
}

impl Server {
    fn get(&self, option: &str) -> &str {
        match option {
            "host" => &self.host,
            "user" => &self.user,
            _ => &self.port,
        }
    }

    fn set(&mut self, option: &str, value: &str) {
        let field = match option {
            "host" => &mut self.host,
            "user" => &mut self.user,
            "port" => &mut self.port,
            _ => return,
        };
        value.clone_into(field);
    }
}

/// Where a remote's server is by rclone.conf, for a remote whose options name a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RemoteServer {
    configured: Server,
    default_port: &'static str,
}

impl RemoteServer {
    /// Asks rclone about the remote of `fs` (`nas:`, `:sftp,host=box:`). `None` when it is
    /// not reached by a `host` option: another kind of remote, or sftp through an `ssh`
    /// command of the user's own, which names the host itself.
    pub fn find(backend: &dyn Backend, fs: &str) -> Option<Self> {
        let mut params = split_params(&fs[..remote_colon(fs)?]).into_iter();
        let base = params.next()?.0;
        let conf = if base.starts_with(':') {
            Map::new()
        } else {
            match backend.rpc("config/get", json!({ "name": base })).ok()? {
                Value::Object(conf) => conf,
                _ => return None,
            }
        };
        let configured = |key: &str| conf.get(key).and_then(Value::as_str).unwrap_or_default();
        let default_port = match base.strip_prefix(':').unwrap_or_else(|| configured("type")) {
            "sftp" => "22",
            "ftp" => "21",
            "smb" => "445",
            _ => return None,
        };
        let own_ssh = params
            .rfind(|(key, _)| key == "ssh")
            .map_or_else(|| configured("ssh").to_owned(), |(_, ssh)| ssh);
        if !own_ssh.is_empty() {
            return None;
        }
        let mut server = Server::default();
        for option in OPTIONS {
            server.set(option, configured(option));
        }
        Some(Self { configured: server, default_port })
    }

    /// Where the server of `fs` is, with what its connection string overrides.
    fn current(&self, fs: &str) -> Server {
        let mut server = self.configured.clone();
        for (key, value) in split_params(fs.trim_end_matches(':')).iter().skip(1) {
            server.set(key, value);
        }
        server
    }

    /// The server of `fs` as the user edits it: `me@box:2222`.
    fn text(&self, fs: &str) -> String {
        let Server { host, user, port } = self.current(fs);
        let port = port.parse().ok().filter(|_| port != self.default_port);
        authority(Some(&*user).filter(|u| !u.is_empty()), &host, port)
    }

    /// The fs of `fs`'s remote with its server at `to`: what differs from rclone.conf goes
    /// into the connection string, after the options it has already.
    fn moved(&self, fs: &str, to: &Endpoint) -> String {
        let mut server = Server { host: to.host.clone(), ..Server::default() };
        server.user = to.user.clone().unwrap_or_default();
        server.port = to.port.map(|p| p.to_string()).unwrap_or_default();
        let mut params = split_params(fs.trim_end_matches(':')).into_iter();
        let mut out = params.next().map(|(base, _)| base).unwrap_or_default();
        for (key, value) in params.filter(|(key, _)| !OPTIONS.contains(&key.as_str())) {
            let _ = write!(out, ",{key}={}", conn_quote(&value));
        }
        // No port is the protocol's own, not the one `rclone.conf` has for the other host.
        if server.port.is_empty() && !self.configured.port.is_empty() {
            self.default_port.clone_into(&mut server.port);
        }
        for option in OPTIONS {
            if server.get(option) != self.configured.get(option) {
                let _ = write!(out, ",{option}={}", conn_quote(server.get(option)));
            }
        }
        out.push(':');
        out
    }
}

/// The server `loc` is on, as the user edits it; `None` when it has no host to change.
/// `remote` is what [`RemoteServer::find`] told of a remote.
pub fn text(loc: &Location, remote: Option<&RemoteServer>) -> Option<String> {
    match &loc.endpoint {
        Some(endpoint) => Some(endpoint.authority()),
        None => remote.map(|r| r.text(&loc.fs)),
    }
}

/// `loc`'s path on the server `typed` names (`me@box:2222`), reached as `loc` is.
///
/// # Errors
/// Says what is wrong with `typed`: no host, a bad port, or more than a server.
pub fn changed(
    loc: &Location,
    remote: Option<&RemoteServer>,
    typed: &str,
) -> Result<Destination, String> {
    let typed = typed.trim();
    if typed.is_empty() || typed.contains('/') || typed.contains(char::is_whitespace) {
        return Err(tr!("host-only"));
    }
    if let Some(endpoint) = &loc.endpoint {
        let mut address = Address::parse(endpoint.scheme, typed)?;
        address.path.clone_from(&loc.path);
        return Ok(Destination::of(address));
    }
    let address = Address::parse(Scheme::Sftp, typed)?;
    // The remote's own password is `rclone.conf`'s.
    let (Some(remote), None) = (remote, address.password) else { return Err(tr!("host-only")) };
    Ok(Destination::Ready(Location::new(remote.moved(&loc.fs, &address.endpoint), &*loc.path)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rclone::FakeBackend;

    fn find(conf: Value, fs: &str) -> Option<RemoteServer> {
        RemoteServer::find(&FakeBackend::new(move |_, _| Ok(conf.clone())), fs)
    }

    /// What the field shows for `fs`, and the fs after `typed` replaced it.
    fn change(conf: &Value, fs: &str, typed: &str) -> (String, String) {
        let remote = find(conf.clone(), fs);
        let loc = Location::new(fs, "/srv/x");
        let shown = text(&loc, remote.as_ref()).unwrap();
        match changed(&loc, remote.as_ref(), typed).unwrap() {
            Destination::Ready(to) => {
                assert_eq!(to.path, "/srv/x");
                (shown, to.fs)
            }
            Destination::Login(a) => panic!("{typed} wants a login: {a:?}"),
        }
    }

    #[test]
    fn a_remote_is_overridden_where_it_differs_from_rclone_conf() {
        let conf = json!({"type": "sftp", "host": "ws1", "user": "me", "port": "2222"});
        let on = |fs: &str, typed: &str| change(&conf, fs, typed);
        let shown = "me@ws1:2222".to_owned();
        assert_eq!(on("ws:", "me@ws2:2222"), (shown.clone(), "ws,host=ws2:".into()));
        assert_eq!(on("ws:", "me@ws2"), (shown.clone(), "ws,host=ws2,port=22:".into()));
        assert_eq!(on("ws:", "you@ws1:2222"), (shown.clone(), "ws,user=you:".into()));
        assert_eq!(on("ws:", "ws1:2222"), (shown, "ws,user='':".into()));
        // Changed again, or back: no option comes twice, and the others stay.
        let (shown, fs) = on("ws,host=ws2,shell_type=unix:", "me@[::1]:2222");
        assert_eq!((&*shown, &*fs), ("me@ws2:2222", "ws,shell_type=unix,host='::1':"));
        assert_eq!(on(&fs, "me@ws1:2222"), ("me@[::1]:2222".into(), "ws,shell_type=unix:".into()));
    }

    #[test]
    fn a_connection_string_keeps_its_other_options() {
        let fs = ":sftp,host=ws1,key_file='/k/a:b':";
        let (shown, to) = change(&json!({}), fs, "me@ws2:22");
        assert_eq!((&*shown, &*to), ("ws1", ":sftp,key_file='/k/a:b',host=ws2,user=me,port=22:"));
    }

    #[test]
    fn only_remotes_with_a_host_option_have_one_to_change() {
        assert_eq!(find(json!({"type": "s3"}), "s3:"), None);
        assert_eq!(find(json!({}), "gone:"), None);
        let own = json!({"type": "sftp", "host": "ws1", "ssh": "ssh me@ws1"});
        assert_eq!(find(own.clone(), "ws:"), None);
        assert!(find(own, "ws,ssh='':").is_some());
        assert_eq!(find(json!({}), "/"), None);
        assert!(find(json!({"type": "smb", "host": "nas"}), "nas:").is_some());
    }

    #[test]
    fn a_server_by_address_keeps_its_protocol_and_path() {
        let parse = |s: &str| match Location::parse_address(s, None, "/".as_ref(), "/".as_ref()) {
            Ok(Destination::Ready(loc)) => loc,
            other => panic!("{other:?}"),
        };
        let loc = parse("sftp://me@ws1:2222/~/docs");
        assert_eq!(text(&loc, None).as_deref(), Some("me@ws1:2222"));
        let to = changed(&loc, None, " me@ws2 ");
        assert_eq!(to, Ok(Destination::Ready(parse("sftp://me@ws2/~/docs"))));
        // An account on a protocol with passwords logs in first, as in Go to.
        let dav = parse("webdav://h/files");
        assert!(
            matches!(changed(&dav, None, "me@h2"), Ok(Destination::Login(a)) if a.path == "files")
        );
        for bad in ["", "  ", "ws2/srv", "sftp://ws2", "a b", "ws2:port"] {
            assert!(changed(&loc, None, bad).is_err(), "{bad:?}");
        }
        let nas = find(json!({"type": "smb", "host": "nas"}), "nas:");
        assert!(changed(&Location::new("nas:", ""), nas.as_ref(), "me:pw@nas2").is_err());
    }
}
