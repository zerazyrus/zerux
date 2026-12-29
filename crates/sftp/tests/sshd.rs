//! Every action against a throwaway OpenSSH server (`/usr/sbin/sshd` with a
//! temp host key, authorized key and config, listening on 127.0.0.1) serving temp directories.

#![cfg(target_os = "macos")]

use futures::future::BoxFuture;
use serde_json::{json, Value};
use std::net::TcpListener;
use std::path::Path;
use std::process::{Child, Command, Stdio};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::sync::broadcast;
use zerux_sftp::types::{SshTarget, SshTargetCreateInput, SFTP_SUDO_PASSWORD_REQUIRED, SFTP_SUDO_PASSWORD_WRONG};
use zerux_sftp::{AppHost, Service, CONFIG_CHANGED_CHANNEL};

const SSHD: &str = "/usr/sbin/sshd";
const SFTP_SERVER: &str = "/usr/libexec/sftp-server";
const SUDO_PASSWORD: &str = "s3cret";

struct Sshd {
    child: Child,
    port: u16,
    client_key: String,
    _dir: tempfile::TempDir,
}

impl Drop for Sshd {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

fn write_executable(path: &Path, text: &str) {
    use std::os::unix::fs::PermissionsExt;
    std::fs::write(path, text).unwrap();
    std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755)).unwrap();
}

fn keygen(path: &Path) {
    let status = Command::new("ssh-keygen").args(["-q", "-t", "ed25519", "-N", "", "-f"]).arg(path).status().unwrap();
    assert!(status.success());
}

fn start_sshd() -> Sshd {
    let dir = tempfile::tempdir().unwrap();
    let d = dir.path().canonicalize().unwrap();
    keygen(&d.join("host_key"));
    keygen(&d.join("client_key"));
    std::fs::copy(d.join("client_key.pub"), d.join("authorized_keys")).unwrap();
    // The remote end of `sudo su root`: a stand-in sudo that checks the password on stdin, and
    // a no-op chown because macOS chown lacks GNU `--reference`.
    let fakebin = d.join("fakebin");
    std::fs::create_dir(&fakebin).unwrap();
    write_executable(
        &fakebin.join("sudo"),
        &format!(
            "#!/bin/sh\nIFS= read -r pw\nif [ \"$pw\" != '{SUDO_PASSWORD}' ]; then echo 'Sorry, try again.' >&2; echo 'sudo: 1 incorrect password attempt' >&2; exit 1; fi\n\
             if [ \"$1\" != -S ] || [ \"$2\" != -p ] || [ \"$3\" != '' ] || [ \"$4\" != su ] || [ \"$5\" != root ] || [ \"$6\" != -c ]; then echo \"unexpected sudo args: $*\" >&2; exit 2; fi\n\
             exec /bin/sh -c \"$7\"\n"
        ),
    );
    write_executable(&fakebin.join("chown"), "#!/bin/sh\nexit 0\n");
    let port = TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
    let config = format!(
        "Port {port}\nListenAddress 127.0.0.1\nHostKey {d}/host_key\nAuthorizedKeysFile {d}/authorized_keys\nPidFile {d}/sshd.pid\n\
         StrictModes no\nPasswordAuthentication no\nKbdInteractiveAuthentication no\nUsePAM no\n\
         Subsystem sftp {SFTP_SERVER}\nSetEnv PATH={fakebin}:/usr/bin:/bin\n",
        d = d.display(),
        fakebin = fakebin.display(),
    );
    std::fs::write(d.join("sshd_config"), config).unwrap();
    let child = Command::new(SSHD)
        .args(["-D", "-e", "-f"])
        .arg(d.join("sshd_config"))
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(10);
    while std::net::TcpStream::connect(("127.0.0.1", port)).is_err() {
        assert!(Instant::now() < deadline, "sshd did not start");
        std::thread::sleep(Duration::from_millis(50));
    }
    Sshd { child, port, client_key: d.join("client_key").to_string_lossy().into_owned(), _dir: dir }
}

/// The app's SSH host registry and workspace list, in memory.
struct TestHost {
    targets: Mutex<Vec<SshTarget>>,
}

impl AppHost for TestHost {
    fn list_targets(&self) -> Vec<SshTarget> {
        self.targets.lock().unwrap().clone()
    }
    fn add_target(&self, input: SshTargetCreateInput) -> BoxFuture<'_, Result<SshTarget, String>> {
        Box::pin(async move {
            let mut target: SshTarget = serde_json::from_value(serde_json::to_value(&input).unwrap()).unwrap();
            let mut targets = self.targets.lock().unwrap();
            target.id = format!("ssh-added-{}", targets.len());
            targets.push(target.clone());
            Ok(target)
        })
    }
}

fn user() -> String {
    std::env::var("USER").unwrap()
}

fn target(id: &str, sshd: &Sshd) -> SshTarget {
    serde_json::from_value(json!({
        "id": id,
        "label": format!("zerux-sftp-test-{id}"),
        "host": "127.0.0.1",
        "port": sshd.port,
        "username": user(),
        "identityFile": sshd.client_key,
        "identitiesOnly": true,
        "identityAgent": "none",
        "source": "manual",
    }))
    .unwrap()
}

fn path(p: &Path) -> String {
    p.to_string_lossy().into_owned()
}

async fn call(service: &Service, channel: &str, request: Value) -> Result<Value, String> {
    service.invoke(channel, vec![request]).await
}

fn write(p: &Path, text: &str) {
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, text).unwrap();
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn channels_against_a_real_sftp_server() {
    let sshd = start_sshd();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let workspace = root.join("workspace");
    let remote = root.join("remote");
    std::fs::create_dir_all(&workspace).unwrap();
    std::fs::create_dir_all(&remote).unwrap();
    let (ws, rp) = (path(&workspace), path(&remote));

    let host = Arc::new(TestHost { targets: Mutex::new(vec![target("t1", &sshd)]) });
    let (events, mut rx) = broadcast::channel(64);
    let service = Service::with_host(root.join("data"), events, host.clone());

    // No config yet.
    assert_eq!(call(&service, "getState", json!({ "workspacePath": ws })).await.unwrap(), json!({ "status": "missing", "hasVsCodeConfig": false }));
    assert_eq!(call(&service, "getState", json!({ "workspacePath": "rel" })).await.unwrap_err(), "workspacePath must be an absolute path");
    assert_eq!(call(&service, "list", json!({ "workspacePath": ws, "remotePath": rp })).await.unwrap_err(), "No SFTP connection for workspace");

    // saveProfile normalizes and stores, then emits configChanged.
    let state = call(
        &service,
        "saveProfile",
        json!({ "workspacePath": ws, "previousName": null, "profile": {
            "name": " dev ", "sshTargetId": "t1", "remotePath": format!("{rp}/"), "uploadOnSave": true, "ignore": ["*.log", "secret/", " "],
        }}),
    )
    .await
    .unwrap();
    assert_eq!(rx.try_recv().unwrap(), (CONFIG_CHANGED_CHANNEL.to_owned(), json!([ws])));
    let label = format!("{}@127.0.0.1:{}", user(), sshd.port);
    assert_eq!(
        state,
        json!({
            "status": "ok",
            "hasVsCodeConfig": false,
            "connections": { "activeProfile": "dev", "profiles": [{ "name": "dev", "sshTargetId": "t1", "remotePath": rp, "uploadOnSave": true, "ignore": ["*.log", "secret/"] }] },
            "summary": {
                "profiles": ["dev"], "activeProfile": "dev", "sshTargetId": "t1", "hostLabel": "zerux-sftp-test-t1", "endpoint": label,
                "endpointError": null, "remotePath": rp, "localRoot": ws, "uploadOnSave": true,
            },
        })
    );
    let stored: Value = serde_json::from_str(&read(&root.join("data/sftp-connections.json"))).unwrap();
    assert_eq!(stored[&ws]["activeProfile"], "dev");

    // Upload a tree: ignored files and folders stay local.
    write(&workspace.join("index.php"), "<?php echo 1;");
    write(&workspace.join("app/a.txt"), "aaa");
    write(&workspace.join("app/deep/b.txt"), "bb");
    write(&workspace.join("app/debug.log"), "log");
    write(&workspace.join("secret/key"), "k");
    std::fs::create_dir_all(workspace.join("app/empty")).unwrap();
    let result = call(&service, "upload", json!({ "workspacePath": ws, "localPath": ws })).await.unwrap();
    assert_eq!(result, json!({ "files": 3, "directories": 4, "ignored": 2, "bytes": 18, "localPath": ws, "remotePath": rp }));
    assert_eq!(read(&remote.join("app/deep/b.txt")), "bb");
    assert!(remote.join("app/empty").is_dir());
    assert!(!remote.join("app/debug.log").exists());
    assert!(!remote.join("secret").exists());

    // Listing hides ignored entries; directories first, then names in natural order.
    write(&remote.join("file10.txt"), "1");
    write(&remote.join("file2.txt"), "22");
    write(&remote.join("server.log"), "x");
    let listing = call(&service, "list", json!({ "workspacePath": ws, "remotePath": rp })).await.unwrap();
    let names: Vec<(&str, bool)> = listing.as_array().unwrap().iter().map(|e| (e["name"].as_str().unwrap(), e["isDirectory"].as_bool().unwrap())).collect();
    assert_eq!(names, [("app", true), ("file2.txt", false), ("file10.txt", false), ("index.php", false)]);
    let file2 = &listing[1];
    assert_eq!(file2["path"], format!("{rp}/file2.txt"));
    assert_eq!(file2["size"], 2);
    let mtime = std::fs::metadata(remote.join("file2.txt")).unwrap().modified().unwrap().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
    assert_eq!(file2["mtimeMs"], mtime * 1000);
    let err = call(&service, "list", json!({ "workspacePath": ws, "remotePath": "/etc" })).await.unwrap_err();
    assert_eq!(err, format!("/etc is outside remotePath {rp}"));

    // Downloads, from a remote path and from a local one.
    write(&remote.join("app/new.txt"), "fresh");
    write(&remote.join("app/deep/server.log"), "x");
    let result = call(&service, "downloadRemote", json!({ "workspacePath": ws, "remotePath": format!("{rp}/app") })).await.unwrap();
    assert_eq!(result["files"], 3);
    assert_eq!(result["directories"], 3);
    assert_eq!(result["ignored"], 1);
    assert_eq!(result["localPath"], path(&workspace.join("app")));
    assert_eq!(read(&workspace.join("app/new.txt")), "fresh");
    assert!(!workspace.join("app/deep/server.log").exists());
    let local_file = workspace.join("file10.txt");
    let result = call(&service, "downloadLocal", json!({ "workspacePath": ws, "localPath": path(&local_file) })).await.unwrap();
    assert_eq!(result, json!({ "files": 1, "directories": 0, "ignored": 0, "bytes": 1, "localPath": path(&local_file), "remotePath": format!("{rp}/file10.txt") }));
    assert_eq!(read(&local_file), "1");

    // Read for diff, present and absent.
    let file = call(&service, "readRemoteFile", json!({ "workspacePath": ws, "localPath": path(&workspace.join("index.php")) })).await.unwrap();
    assert_eq!(file, json!({ "remotePath": format!("{rp}/index.php"), "exists": true, "content": "<?php echo 1;", "label": "server (dev)" }));
    let file = call(&service, "readRemoteFile", json!({ "workspacePath": ws, "localPath": path(&workspace.join("nope.txt")) })).await.unwrap();
    assert_eq!(file["exists"], false);
    assert_eq!(file["content"], "");

    // Upload on save skips ignored files and outside paths.
    write(&workspace.join("index.php"), "<?php echo 2;");
    let result = call(&service, "uploadOnSave", json!({ "workspacePath": ws, "localPath": path(&workspace.join("index.php")) })).await.unwrap();
    assert_eq!(result["files"], 1);
    assert_eq!(read(&remote.join("index.php")), "<?php echo 2;");
    assert_eq!(call(&service, "uploadOnSave", json!({ "workspacePath": ws, "localPath": path(&workspace.join("x.log")) })).await.unwrap(), Value::Null);
    assert_eq!(call(&service, "uploadOnSave", json!({ "workspacePath": ws, "localPath": "/elsewhere/a" })).await.unwrap(), Value::Null);

    // The terminal command routes to the same host.
    let command = call(&service, "sshCommand", json!({ "workspacePath": ws })).await.unwrap();
    assert_eq!(
        command,
        format!(
            "ssh -t -p {} -i {} -o 'IdentityAgent=none' -o 'IdentitiesOnly=yes' -- {}@127.0.0.1 'cd \"{rp}\"; exec $SHELL -l'",
            sshd.port,
            sshd.client_key,
            user()
        )
    );

    // A second profile writing as root via `sudo su root`.
    call(
        &service,
        "saveProfile",
        json!({ "workspacePath": ws, "previousName": null, "profile": { "name": "root", "sshTargetId": "t1", "remotePath": rp, "uploadOnSave": false, "ignore": [], "sudo": true } }),
    )
    .await
    .unwrap();
    let state = call(&service, "setProfile", json!({ "workspacePath": ws, "profile": "root" })).await.unwrap();
    assert_eq!(state["summary"]["activeProfile"], "root");
    let account = format!("{}@127.0.0.1", user());
    write(&workspace.join("rooted/new.txt"), "as root");
    let upload = json!({ "workspacePath": ws, "localPath": path(&workspace.join("rooted")) });
    let err = call(&service, "upload", upload.clone()).await.unwrap_err();
    assert_eq!(err, format!("Sudo password needed for {account} ({SFTP_SUDO_PASSWORD_REQUIRED})"));
    call(&service, "setSudoPassword", json!({ "workspacePath": ws, "password": "wrong" })).await.unwrap();
    let err = call(&service, "upload", upload.clone()).await.unwrap_err();
    assert_eq!(err, format!("Wrong sudo password for {account} ({SFTP_SUDO_PASSWORD_WRONG})"));
    // The wrong password was forgotten, and the temp copies removed.
    assert_eq!(call(&service, "upload", upload.clone()).await.unwrap_err(), format!("Sudo password needed for {account} ({SFTP_SUDO_PASSWORD_REQUIRED})"));
    let leftovers = std::fs::read_dir("/tmp").unwrap().filter_map(|e| e.ok()).filter(|e| e.file_name().to_string_lossy().starts_with(".zerux-")).count();
    assert_eq!(leftovers, 0);
    call(&service, "setSudoPassword", json!({ "workspacePath": ws, "password": SUDO_PASSWORD })).await.unwrap();
    let result = call(&service, "upload", upload.clone()).await.unwrap();
    assert_eq!(result["files"], 1);
    assert_eq!(result["directories"], 1);
    assert_eq!(read(&remote.join("rooted/new.txt")), "as root");
    // Existing files are overwritten in place.
    write(&workspace.join("rooted/new.txt"), "again");
    call(&service, "upload", upload).await.unwrap();
    assert_eq!(read(&remote.join("rooted/new.txt")), "again");

    // Disconnect drops the pooled connection; the next call reconnects.
    assert_eq!(call(&service, "disconnect", json!({ "workspacePath": ws })).await.unwrap(), Value::Null);
    let listing = call(&service, "list", json!({ "workspacePath": ws, "remotePath": format!("{rp}/rooted") })).await.unwrap();
    assert_eq!(listing.as_array().unwrap().len(), 1);

    // Deleting the active profile falls back to the first one; deleting the last removes the entry.
    let state = call(&service, "deleteProfile", json!({ "workspacePath": ws, "profile": "root" })).await.unwrap();
    assert_eq!(state["summary"]["activeProfile"], "dev");
    let state = call(&service, "deleteProfile", json!({ "workspacePath": ws, "profile": "dev" })).await.unwrap();
    assert_eq!(state, json!({ "status": "missing", "hasVsCodeConfig": false }));
    while rx.try_recv().is_ok() {}

    // A removed SSH host surfaces as an endpoint error, not a failure.
    call(&service, "saveProfile", json!({ "workspacePath": ws, "previousName": null, "profile": { "name": "gone", "sshTargetId": "t1", "remotePath": rp, "uploadOnSave": false, "ignore": [] } }))
        .await
        .unwrap();
    host.targets.lock().unwrap().clear();
    call(&service, "disconnect", json!({ "workspacePath": ws })).await.unwrap();
    let state = call(&service, "getState", json!({ "workspacePath": ws })).await.unwrap();
    assert_eq!(state["summary"]["hostLabel"], Value::Null);
    assert_eq!(state["summary"]["endpointError"], "The SSH host of profile \"gone\" was removed from Zerux; edit it");
}

#[tokio::test(flavor = "multi_thread")]
async fn imports_vscode_sftp_json_and_transfers_with_it() {
    let sshd = start_sshd();
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().canonicalize().unwrap();
    let remote = root.join("remote");
    std::fs::create_dir_all(&remote).unwrap();
    let rp = path(&remote);
    let reuse = root.join("reuse");
    let create = root.join("create");
    let configured = root.join("configured");
    let broken = root.join("broken");
    let plain = root.join("plain");
    std::fs::create_dir_all(&plain).unwrap();

    // Same host+port+user as the saved host: reused. An unknown name: a new host is created.
    write(
        &reuse.join(".vscode/sftp.json"),
        &format!(
            "// comment\n{{ \"name\": \"site\", \"host\": \"127.0.0.1\", \"port\": {}, \"username\": \"{}\", \"remotePath\": \"{rp}/\",\n\
             \"ignore\": [\"*.tmp\"], \"defaultProfile\": \"site\", \"profiles\": {{ \"site\": {{ \"uploadOnSave\": true }}, \"other\": {{ \"remotePath\": \"/srv/other\", \"password\": \"x\" }} }}, }}",
            sshd.port,
            user()
        ),
    );
    write(
        &create.join(".vscode/sftp.json"),
        "{ \"host\": \"zerux-unknown.invalid\", \"username\": \"deploy\", \"remotePath\": \"/var/www\", \"privateKeyPath\": \"~/.ssh/id_x\" }",
    );
    write(&configured.join(".vscode/sftp.json"), "{ \"host\": \"h\", \"remotePath\": \"/x\" }");
    write(&broken.join(".vscode/sftp.json"), "{ \"host\": ");

    let host = Arc::new(TestHost {
        targets: Mutex::new(vec![target("t1", &sshd)]),
    });
    let (events, _rx) = broadcast::channel(64);
    let service = Service::with_host(root.join("data"), events, host.clone());
    call(&service, "saveProfile", json!({ "workspacePath": path(&configured), "previousName": null, "profile": { "name": "p", "sshTargetId": "t1", "remotePath": "/x", "uploadOnSave": false, "ignore": [] } }))
        .await
        .unwrap();

    let state = call(&service, "getState", json!({ "workspacePath": path(&reuse) })).await.unwrap();
    assert_eq!(state, json!({ "status": "missing", "hasVsCodeConfig": true }));
    let result = call(&service, "importFromVsCode", json!({ "workspacePath": path(&reuse) })).await.unwrap();
    assert_eq!(
        result,
        json!({
            "workspacePath": path(&reuse), "profiles": ["site", "other"], "hostsCreated": [], "hostsReused": ["zerux-sftp-test-t1"],
            "hostsNeedingCredentials": ["zerux-sftp-test-t1"], "skipped": [],
        })
    );
    let state = call(&service, "getState", json!({ "workspacePath": path(&reuse) })).await.unwrap();
    assert_eq!(state["connections"]["activeProfile"], "site");
    assert_eq!(state["connections"]["profiles"][0], json!({ "name": "site", "sshTargetId": "t1", "remotePath": rp, "uploadOnSave": true, "ignore": [".vscode", ".git", ".DS_Store", "*.tmp"] }));
    write(&reuse.join("a.txt"), "imported");
    write(&reuse.join("b.tmp"), "skip");
    let result = call(&service, "upload", json!({ "workspacePath": path(&reuse), "localPath": path(&reuse) })).await.unwrap();
    assert_eq!(result["files"], 1);
    assert_eq!(result["ignored"], 2);
    assert_eq!(read(&remote.join("a.txt")), "imported");

    let folders = [&reuse, &create, &configured, &broken, &plain].map(|p| path(p));
    let all = call(&service, "importAllFromVsCode", json!({ "workspacePaths": folders })).await.unwrap();
    assert_eq!(all["alreadyConfigured"], json!([path(&reuse), path(&configured)]));
    assert_eq!(all["failed"], json!([{ "workspacePath": path(&broken), "error": "sftp.json is not valid JSON (ValueExpected)" }]));
    assert_eq!(
        all["imported"],
        json!([{
            "workspacePath": path(&create), "profiles": ["default"], "hostsCreated": ["zerux-unknown.invalid"], "hostsReused": [],
            "hostsNeedingCredentials": [], "skipped": [],
        }])
    );
    let created = host.targets.lock().unwrap()[1].clone();
    assert_eq!(
        serde_json::to_value(&created).unwrap(),
        json!({
            "id": "ssh-added-1", "label": "zerux-unknown.invalid", "configHost": "zerux-unknown.invalid", "host": "zerux-unknown.invalid",
            "port": 22, "username": "deploy", "identityFile": format!("{}/.ssh/id_x", std::env::var("HOME").unwrap()), "source": "manual",
        })
    );
}
