//! Typed wrappers for the rc methods remote-sync-explorer uses.

use serde::Deserialize;
use serde_json::{Value, json};

use super::backend::{Backend, Local, RpcError};

/// One entry of `operations/list`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(rename_all = "PascalCase")]
pub struct ListItem {
    pub name: String,
    #[serde(default)]
    pub size: i64,
    #[serde(default)]
    pub mod_time: String,
    #[serde(default)]
    pub is_dir: bool,
}

#[derive(Deserialize)]
struct ListReply {
    #[serde(default)]
    list: Vec<ListItem>,
}

/// `job/status`.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct JobStatus {
    pub id: i64,
    pub finished: bool,
    pub success: bool,
    #[serde(default)]
    pub error: String,
    /// What the method returned, once the job has finished.
    #[serde(default)]
    pub output: Option<Value>,
}

/// One file in `core/stats`' `transferring` list.
#[derive(Debug, Clone, PartialEq, Deserialize)]
pub struct Transferring {
    pub name: String,
    #[serde(default)]
    pub bytes: i64,
    #[serde(default)]
    pub size: i64,
}

/// `core/stats` for one group.
#[derive(Debug, Clone, Default, PartialEq, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    #[serde(default)]
    pub bytes: i64,
    #[serde(default)]
    pub total_bytes: i64,
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub eta: Option<f64>,
    #[serde(default)]
    pub transfers: i64,
    #[serde(default)]
    pub total_transfers: i64,
    #[serde(default)]
    pub errors: i64,
    #[serde(default)]
    pub last_error: String,
    #[serde(default)]
    pub transferring: Vec<Transferring>,
    /// Entries listed so far: what a directory copy counts before its total is known.
    #[serde(default)]
    pub listed: i64,
}

fn decode<T: for<'de> Deserialize<'de>>(method: &str, v: Value) -> Result<T, RpcError> {
    serde_json::from_value(v).map_err(|e| {
        let local = Local::UnexpectedReply { method: method.to_owned(), error: e.to_string() };
        RpcError::local(0, local)
    })
}

/// Lists one directory (not recursive).
///
/// # Errors
/// Returns rclone's error, e.g. when the directory does not exist.
pub fn list(b: &dyn Backend, fs: &str, remote: &str) -> Result<Vec<ListItem>, RpcError> {
    let v = b.rpc("operations/list", json!({ "fs": fs, "remote": remote, "opt": {} }))?;
    Ok(decode::<ListReply>("operations/list", v)?.list)
}

/// How long a listing waits to connect, and for the server between two answers: less
/// than rclone's defaults (1 minute and 5), which transfers keep.
const LIST_CONNECT_TIMEOUT: &str = "15s";
const LIST_IDLE_TIMEOUT: &str = "60s";

/// Starts listing one directory (not recursive) as an rclone job, which `job/stop` can
/// cancel. Returns its job id; [`listed`] reads the entries from its finished status.
///
/// # Errors
/// Returns rclone's error when the job cannot be started.
pub fn list_job(b: &dyn Backend, fs: &str, remote: &str) -> Result<i64, RpcError> {
    let config = json!({ "ConnectTimeout": LIST_CONNECT_TIMEOUT, "Timeout": LIST_IDLE_TIMEOUT });
    submit(
        b,
        "operations/list",
        json!({ "fs": fs, "remote": remote, "opt": {}, "_config": config }),
    )
}

/// The entries of a finished [`list_job`].
///
/// # Errors
/// Returns the job's error, e.g. when the directory does not exist.
pub fn listed(status: &JobStatus) -> Result<Vec<ListItem>, RpcError> {
    if !status.success {
        return Err(RpcError::new(500, &status.error));
    }
    let output = status.output.clone().unwrap_or_else(|| json!({}));
    Ok(decode::<ListReply>("operations/list", output)?.list)
}

/// # Errors
/// Returns rclone's error.
pub fn mkdir(b: &dyn Backend, fs: &str, remote: &str) -> Result<(), RpcError> {
    b.rpc("operations/mkdir", json!({ "fs": fs, "remote": remote })).map(drop)
}

/// Moves or renames one file.
///
/// # Errors
/// Returns rclone's error.
pub fn movefile(
    b: &dyn Backend,
    src_fs: &str,
    src_remote: &str,
    dst_fs: &str,
    dst_remote: &str,
) -> Result<(), RpcError> {
    b.rpc(
        "operations/movefile",
        json!({ "srcFs": src_fs, "srcRemote": src_remote, "dstFs": dst_fs, "dstRemote": dst_remote }),
    )
    .map(drop)
}

/// Moves a whole directory (`sync/move`), synchronously.
///
/// # Errors
/// Returns rclone's error.
pub fn move_dir(b: &dyn Backend, src_fs: &str, dst_fs: &str) -> Result<(), RpcError> {
    b.rpc("sync/move", move_dir_params(src_fs, dst_fs)).map(drop)
}

pub fn move_dir_params(src_fs: &str, dst_fs: &str) -> Value {
    json!({ "srcFs": src_fs, "dstFs": dst_fs, "createEmptySrcDirs": true, "deleteEmptySrcDirs": true })
}

/// rse's own copy and move (`librclone-rse/resume`): it skips files the target already has, and
/// resumes a file a stopped or failed job left half done where the target allows it (see
/// [`resumable`]). Runs as a job, like `sync/copy`, with stats in [`job_group`].
pub const COPY: &str = "rse/copy";

/// The parameters of [`COPY`] for a file (`src_remote` in `src_fs` to `dst_remote` in
/// `dst_fs`), or for a directory with `is_dir`, where the remotes may be empty to take
/// the fs roots. A directory's empty directories are copied too; a move deletes the
/// source directories it empties, but not the source root.
pub fn copy_params(
    src_fs: &str,
    src_remote: &str,
    dst_fs: &str,
    dst_remote: &str,
    is_dir: bool,
    moving: bool,
) -> Value {
    json!({
        "srcFs": src_fs,
        "srcRemote": src_remote,
        "dstFs": dst_fs,
        "dstRemote": dst_remote,
        "isDir": is_dir,
        "move": moving,
        "createEmptySrcDirs": is_dir,
    })
}

/// rclone's own call for [`COPY`] with `params`, for an rclone without rse's additions
/// (an external `rclone rcd`): the same copy or move, without resuming.
pub fn plain_copy(params: &Value) -> (&'static str, Value) {
    let s = |key: &str| params[key].clone();
    let moving = params["move"].as_bool().unwrap_or(false);
    if params["isDir"].as_bool().unwrap_or(false) {
        let (src, dst) = (s("srcFs"), s("dstFs"));
        if moving {
            (
                "sync/move",
                json!({ "srcFs": src, "dstFs": dst, "createEmptySrcDirs": true, "deleteEmptySrcDirs": true }),
            )
        } else {
            ("sync/copy", json!({ "srcFs": src, "dstFs": dst, "createEmptySrcDirs": true }))
        }
    } else {
        let method = if moving { "operations/movefile" } else { "operations/copyfile" };
        let pair = json!({
            "srcFs": s("srcFs"), "srcRemote": s("srcRemote"), "dstFs": s("dstFs"), "dstRemote": s("dstRemote"),
        });
        (method, pair)
    }
}

/// Whether `e` says the rclone answering has no such rc call.
pub fn is_unknown_method(e: &RpcError) -> bool {
    e.message.contains("couldn't find method")
}

/// How [`COPY`] writes to a target, from [`resumable`].
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Deserialize)]
pub struct CopyTarget {
    /// A stopped file is resumed instead of started over.
    pub resumable: bool,
    /// Files can be sent in chunks the target puts together (`chunked` of [`COPY`]).
    /// Missing from an older rse/resumable, which never sends chunks.
    #[serde(default)]
    pub chunked: bool,
}

/// How [`COPY`] from `src_fs` to `dst_fs` writes: whether it resumes a stopped file
/// instead of starting it over, when the target is the local disk or an sftp server
/// reached through an `ssh` command, and whether it can send files in chunks, onto a
/// target that puts a file together from them (a multipart upload, as on S3).
///
/// # Errors
/// Returns rclone's error, e.g. for an unknown remote.
pub fn resumable(b: &dyn Backend, src_fs: &str, dst_fs: &str) -> Result<CopyTarget, RpcError> {
    let v = b.rpc("rse/resumable", json!({ "srcFs": src_fs, "dstFs": dst_fs }))?;
    decode::<CopyTarget>("rse/resumable", v)
}

/// Removes the empty directories under `remote` in `fs`, and `remote` itself too when it
/// ends up empty and `leave_root` is false.
///
/// # Errors
/// Returns rclone's error.
pub fn rmdirs(b: &dyn Backend, fs: &str, remote: &str, leave_root: bool) -> Result<(), RpcError> {
    b.rpc("operations/rmdirs", json!({ "fs": fs, "remote": remote, "leaveRoot": leave_root }))
        .map(drop)
}

/// # Errors
/// Returns rclone's error.
pub fn rmdir(b: &dyn Backend, fs: &str, remote: &str) -> Result<(), RpcError> {
    b.rpc("operations/rmdir", json!({ "fs": fs, "remote": remote })).map(drop)
}

/// Starts `method` as an rclone job and returns its job id.
///
/// # Errors
/// Returns rclone's error when the job cannot be started.
pub fn submit(b: &dyn Backend, method: &str, mut params: Value) -> Result<i64, RpcError> {
    if let Value::Object(map) = &mut params {
        map.insert("_async".to_owned(), Value::Bool(true));
    }
    let v = b.rpc(method, params)?;
    v.get("jobid")
        .and_then(Value::as_i64)
        .ok_or_else(|| RpcError::local(0, Local::NoJobId { method: method.to_owned() }))
}

/// # Errors
/// Returns rclone's error, e.g. for an unknown job.
pub fn job_status(b: &dyn Backend, jobid: i64) -> Result<JobStatus, RpcError> {
    decode("job/status", b.rpc("job/status", json!({ "jobid": jobid }))?)
}

/// # Errors
/// Returns rclone's error, e.g. for an unknown job.
pub fn job_stop(b: &dyn Backend, jobid: i64) -> Result<(), RpcError> {
    b.rpc("job/stop", json!({ "jobid": jobid })).map(drop)
}

/// The stats group rclone uses for an async job.
pub fn job_group(jobid: i64) -> String {
    format!("job/{jobid}")
}

/// # Errors
/// Returns rclone's error.
pub fn stats(b: &dyn Backend, group: &str) -> Result<Stats, RpcError> {
    decode("core/stats", b.rpc("core/stats", json!({ "group": group }))?)
}

/// Drops a finished job's stats group so it does not accumulate.
///
/// # Errors
/// Returns rclone's error.
pub fn stats_delete(b: &dyn Backend, group: &str) -> Result<(), RpcError> {
    b.rpc("core/stats-delete", json!({ "group": group })).map(drop)
}

/// The names of the configured remotes, without the trailing colon, sorted.
pub fn listremotes(b: &dyn Backend) -> Result<Vec<String>, RpcError> {
    let v = b.rpc("config/listremotes", json!({}))?;
    let mut names: Vec<String> = v
        .get("remotes")
        .and_then(Value::as_array)
        .map(|a| a.iter().filter_map(Value::as_str).map(str::to_owned).collect())
        .unwrap_or_default();
    names.sort();
    Ok(names)
}

/// The configured remotes and their backend types (`sftp`, `s3`, …), sorted by name. A
/// remote whose type cannot be read, such as one defined only in the environment, gets
/// an empty type.
///
/// # Errors
/// Returns rclone's error from listing the remotes.
pub fn remotes(b: &dyn Backend) -> Result<Vec<(String, String)>, RpcError> {
    let names = listremotes(b)?;
    let dump = b.rpc("config/dump", json!({})).unwrap_or_default();
    Ok(names
        .into_iter()
        .map(|name| {
            let kind = dump.get(&name).and_then(|r| r.get("type")).and_then(Value::as_str);
            let kind = kind.unwrap_or_default().to_owned();
            (name, kind)
        })
        .collect())
}

/// rclone's `obscure`: the form rclone.conf and connection strings hold passwords in.
///
/// # Errors
/// Returns rclone's error.
pub fn obscure(b: &dyn Backend, clear: &str) -> Result<String, RpcError> {
    let v = b.rpc("core/obscure", json!({ "clear": clear }))?;
    v.get("obscured")
        .and_then(Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| RpcError::new(0, "core/obscure returned nothing"))
}

/// rclone's own version string, e.g. `v1.75.2`.
///
/// # Errors
/// Returns rclone's error.
pub fn version(b: &dyn Backend) -> Result<String, RpcError> {
    let v = b.rpc("core/version", json!({}))?;
    Ok(v.get("version").and_then(Value::as_str).unwrap_or("unknown").to_owned())
}

/// Sets the number of parallel transfers and checkers.
///
/// # Errors
/// Returns rclone's error.
pub fn set_parallelism(b: &dyn Backend, transfers: u32, checkers: u32) -> Result<(), RpcError> {
    b.rpc("options/set", json!({ "main": { "Transfers": transfers, "Checkers": checkers } }))
        .map(drop)
}

/// Stops rclone from prompting on the terminal for a config password.
///
/// # Errors
/// Returns rclone's error.
pub fn disable_ask_password(b: &dyn Backend) -> Result<(), RpcError> {
    b.rpc("options/set", json!({ "main": { "AskPassword": false } })).map(drop)
}

/// # Errors
/// Returns rclone's error.
pub fn set_config_path(b: &dyn Backend, path: &str) -> Result<(), RpcError> {
    b.rpc("config/setpath", json!({ "path": path })).map(drop)
}

/// # Errors
/// Returns rclone's error, e.g. for a wrong password.
pub fn unlock_config(b: &dyn Backend, password: &str) -> Result<(), RpcError> {
    b.rpc("config/unlock", json!({ "configPassword": password })).map(drop)
}

/// # Errors
/// Returns rclone's error.
pub fn noop(b: &dyn Backend, input: Value) -> Result<Value, RpcError> {
    b.rpc("rc/noop", input)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rclone::FakeBackend;

    #[test]
    fn list_decodes_rclone_reply() {
        let b = FakeBackend::new(|_, _| {
            Ok(json!({"list": [
                {"Path": "a/x.txt", "Name": "x.txt", "Size": 3, "MimeType": "text/plain",
                 "ModTime": "2026-10-22T02:32:00.123+08:00", "IsDir": false},
                {"Path": "a/d", "Name": "d", "Size": -1, "ModTime": "2026-10-22T02:32:00Z", "IsDir": true}
            ]}))
        });
        let items = list(&b, "/", "a").unwrap();
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].name, "x.txt");
        assert_eq!(items[0].size, 3);
        assert!(items[1].is_dir);
        assert_eq!(
            b.calls_to("operations/list"),
            vec![json!({"fs": "/", "remote": "a", "opt": {}})]
        );
    }

    #[test]
    fn submit_adds_async_and_reads_jobid() {
        let b = FakeBackend::new(|_, _| Ok(json!({"jobid": 7})));
        assert_eq!(submit(&b, "sync/copy", json!({"srcFs": "a:", "dstFs": "b:"})).unwrap(), 7);
        assert_eq!(b.calls_to("sync/copy")[0]["_async"], json!(true));
    }

    #[test]
    fn copy_params_name_rse_copy_parameters() {
        let p = copy_params("/a", "x", "box:", "y", false, true);
        assert_eq!(
            p,
            json!({"srcFs": "/a", "srcRemote": "x", "dstFs": "box:", "dstRemote": "y",
                   "isDir": false, "move": true, "createEmptySrcDirs": false})
        );
        assert_eq!(copy_params("/a", "", "/b", "", true, false)["createEmptySrcDirs"], json!(true));
    }

    #[test]
    fn resumable_reads_the_reply() {
        let b = FakeBackend::new(|_, _| Ok(json!({"resumable": true})));
        assert_eq!(
            resumable(&b, "/", "box:").unwrap(),
            CopyTarget { resumable: true, chunked: false }
        );
        assert_eq!(b.calls_to("rse/resumable"), vec![json!({"srcFs": "/", "dstFs": "box:"})]);
        let b = FakeBackend::new(|_, _| Ok(json!({"resumable": false, "chunked": true})));
        assert!(resumable(&b, "/", "s3:").unwrap().chunked);
    }

    #[test]
    fn stats_tolerates_null_eta() {
        let b = FakeBackend::new(|_, _| {
            Ok(json!({"bytes": 5, "totalBytes": 10, "speed": 1.5, "eta": null}))
        });
        let s = stats(&b, "job/1").unwrap();
        assert_eq!((s.bytes, s.total_bytes, s.eta), (5, 10, None));
    }
}
