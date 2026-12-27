//! Metadata already indexed by the installed ChatGPT desktop app. The local
//! Codex app-server's thread/list does not cover ordinary ChatGPT conversations.
use serde_json::Value;
use std::io::Write;
use std::path::Path;
use std::process::{Command, Stdio};

const IDENTITY_ERROR: &str = "ChatGPT history needs a verified user and workspace.";
const READ_ERROR: &str = "Could not read the desktop ChatGPT history index. Try refreshing.";

fn host_id(response: &Value) -> Result<String, String> {
    let user = response["userId"].as_str().unwrap_or_default();
    let routed = response["workspaceRouting"]["chatgptAccountId"].as_str();
    let usage = response["accountId"].as_str();
    let account = routed.or(usage).unwrap_or_default();
    // Both components are required, even when there is just one cached host.
    // Different workspaces can have the same user, and vice versa.
    if response["account"]["type"] != "chatgpt"
        || matches!((routed,usage),(Some(a),Some(b)) if a!=b)
        || [account, user].iter().any(|id| {
            id.is_empty()
                || id.len() > 256
                || id.contains(':')
                || id.chars().any(|c| c.is_control() || c.is_whitespace())
        })
    {
        return Err(IDENTITY_ERROR.into());
    }
    Ok(format!("chatgpt:{account}:{user}"))
}

/// Pass the complete account/read result. The caller may supply accountId
/// from the corresponding usage response when workspaceRouting is unavailable.
pub fn read(account: &Value) -> Result<Vec<Value>, String> {
    let host = host_id(account)?;
    let home = std::env::var_os("CODEX_HOME")
        .filter(|s| !s.is_empty())
        .map(std::path::PathBuf::from)
        .or_else(|| std::env::home_dir().map(|p| p.join(".codex")))
        .ok_or("Could not locate the desktop history folder.")?;
    read_host(&home.join("sqlite/codex.db"), &host)
}

fn read_host(file: &Path, host: &str) -> Result<Vec<Value>, String> {
    if !file.is_absolute() || !file.is_file() {
        return Err(
            "ChatGPT desktop history is unavailable. Open the desktop app to refresh its index."
                .into(),
        );
    }
    // Keep the principal off the process command line. Hex encoding gives SQL
    // a literal only, and the CLI never reads startup commands or extensions.
    let encoded = host.as_bytes().iter().fold(String::new(), |mut s, b| {
        use std::fmt::Write;
        let _ = write!(s, "{b:02x}");
        s
    });
    let query = format!(
        "SELECT c.thread_id AS id, c.display_title AS name,
                CAST(c.source_updated_at AS INTEGER) AS updatedAt
           FROM local_thread_catalog AS c
           JOIN local_thread_catalog_hosts AS h ON h.host_id = c.host_id
          WHERE h.host_kind = 'chatgpt' AND c.host_id = CAST(X'{encoded}' AS TEXT)
            AND c.source_kind = 'chatgpt' AND c.missing_candidate = 0
            AND c.conversation_origin IS NOT 'tpp'
          ORDER BY c.source_updated_at DESC, c.thread_id DESC;\n"
    );
    let mut child = Command::new("/usr/bin/sqlite3")
        .args([
            "-safe",
            "-readonly",
            "-noinit",
            "-json",
            "-batch",
            "-bail",
            "-nofollow",
        ])
        .arg(file)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .map_err(|_| "Reading ChatGPT desktop history requires /usr/bin/sqlite3.")?;
    let sent = child
        .stdin
        .take()
        .is_some_and(|mut pipe| pipe.write_all(query.as_bytes()).is_ok());
    let out = child.wait_with_output().map_err(|_| READ_ERROR)?;
    if !sent || !out.status.success() {
        return Err(READ_ERROR.into());
    }
    if out.stdout.is_empty() {
        return Ok(vec![]);
    }
    let mut rows: Vec<Value> = serde_json::from_slice(&out.stdout).map_err(|_| READ_ERROR)?;
    // Only public conversation URL path components may reach the link opener.
    rows.retain(|row| {
        row["id"].as_str().is_some_and(|id| {
            !id.is_empty()
                && id.len() <= 256
                && id
                    .bytes()
                    .all(|c| c.is_ascii_alphanumeric() || matches!(c, b'_' | b'-'))
        }) && row["name"].is_string()
            && row["updatedAt"].is_i64()
    });
    Ok(rows)
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn both_ids_must_belong_to_one_chatgpt_login() {
        let mut a = json!({"account":{"type":"chatgpt"},"userId":"alice"});
        assert!(host_id(&a).is_err());
        a["accountId"] = json!("work");
        assert_eq!(host_id(&a).unwrap(), "chatgpt:work:alice");
        a["workspaceRouting"] = json!({"chatgptAccountId":"home"});
        assert!(host_id(&a).is_err());
        a["accountId"] = Value::Null;
        assert_eq!(host_id(&a).unwrap(), "chatgpt:home:alice");
        a["userId"] = json!("eve:alice");
        assert!(host_id(&a).is_err());
        a["userId"] = Value::Null;
        assert!(host_id(&a).is_err());
        a["account"]["type"] = json!("apiKey");
        a["userId"] = json!("alice");
        assert!(host_id(&a).is_err());
    }

    #[test]
    fn desktop_reader_is_scoped_sorted_and_read_only() {
        let path = std::env::temp_dir().join(format!(
            "catalog-fixture-{}-{}.db",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos()
        ));
        let sql="CREATE TABLE local_thread_catalog_hosts(host_id, host_kind);
            CREATE TABLE local_thread_catalog(host_id,thread_id,display_title,source_updated_at,source_kind,missing_candidate,conversation_origin);
            INSERT INTO local_thread_catalog_hosts VALUES ('chatgpt:a:u','chatgpt'), ('chatgpt:b:u','chatgpt'), ('chatgpt:a:v','chatgpt');
            INSERT INTO local_thread_catalog VALUES
            ('chatgpt:a:u','old','First',1.4,'chatgpt',0,NULL),
            ('chatgpt:b:u','excluded','Another workspace',5,'chatgpt',0,NULL),
            ('chatgpt:a:v','excluded','Another user',5,'chatgpt',0,NULL),
            ('chatgpt:a:u','excluded','Deleted',5,'chatgpt',1,NULL),
            ('chatgpt:a:u','excluded','Codex',5,'appServer',0,NULL),
            ('chatgpt:a:u','excluded','Separate feed',5,'chatgpt',0,'tpp'),
            ('chatgpt:a:u','../excluded','Invalid path',5,'chatgpt',0,NULL),
            ('chatgpt:a:u','conv-2','Żółw',2.8,'chatgpt',0,NULL);";
        assert!(
            Command::new("/usr/bin/sqlite3")
                .arg("-noinit")
                .arg(&path)
                .arg(sql)
                .status()
                .unwrap()
                .success()
        );
        let before = std::fs::read(&path).unwrap();
        let rows = read_host(&path, "chatgpt:a:u").unwrap();
        assert_eq!(
            rows,
            vec![
                json!({"id":"conv-2","name":"Żółw","updatedAt":2}),
                json!({"id":"old","name":"First","updatedAt":1})
            ]
        );
        assert!(read_host(&path, "chatgpt:absent:u").unwrap().is_empty());
        assert_eq!(std::fs::read(&path).unwrap(), before);
        std::fs::remove_file(path).unwrap();
    }
}
