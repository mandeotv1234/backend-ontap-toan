//! Gọi chương trình `claude` đã đăng nhập trên máy này, thay cho API key.
use serde_json::Value;
use std::{env, process::Stdio, time::Duration};
use tokio::{io::AsyncWriteExt, process::Command, time::timeout};

pub struct Reply {
    pub output: Value,
    pub input_tokens: i64,
    pub output_tokens: i64,
}

/// Gửi một yêu cầu, không cho dùng công cụ nào và bỏ qua mọi cấu hình riêng của máy.
pub async fn ask(model: &str, system: &str, prompt: &str, schema: &str) -> Result<Reply, String> {
    let mut child = Command::new("claude")
        .args(["-p", "--safe-mode", "--strict-mcp-config", "--no-session-persistence", "--tools", ""])
        .args(["--effort", "medium", "--output-format", "json"])
        .args(["--model", model, "--system-prompt", system, "--json-schema", schema])
        .current_dir(env::temp_dir())
        // Có key thì Claude Code sẽ tính tiền theo API; các biến còn lại nó không cần biết.
        .env_remove("ANTHROPIC_API_KEY")
        .env_remove("DATABASE_URL")
        .env_remove("ADMIN_PASSWORD")
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .kill_on_drop(true)
        .spawn()
        .map_err(|e| {
            tracing::error!("claude code: {e}");
            "Không mở được Claude Code. Hãy cài đặt rồi gõ `claude` để đăng nhập"
        })?;
    let mut stdin = child.stdin.take().expect("stdin piped");
    let run = async {
        // Lỗi ghi nghĩa là chương trình đã thoát; nguyên nhân nằm trong kết quả bên dưới.
        let _ = stdin.write_all(prompt.as_bytes()).await;
        drop(stdin);
        child.wait_with_output().await
    };
    let out = timeout(Duration::from_secs(15 * 60), run)
        .await
        .map_err(|_| "Claude trả lời quá lâu, hãy giảm số câu rồi thử lại")?
        .map_err(|e| format!("Claude Code bị lỗi: {e}"))?;
    read(&out.stdout).inspect_err(|_| {
        tracing::error!("claude code ({}): {} {}", out.status, String::from_utf8_lossy(&out.stdout), String::from_utf8_lossy(&out.stderr));
    })
}
fn read(stdout: &[u8]) -> Result<Reply, String> {
    let mut v: Value = serde_json::from_slice(stdout).map_err(|_| "Claude Code không trả lời. Hãy gõ `claude` trong cửa sổ dòng lệnh để kiểm tra đăng nhập")?;
    if v["is_error"] != false {
        return Err(format!("Claude Code báo lỗi: {}", v["result"].as_str().unwrap_or("không rõ nguyên nhân")));
    }
    let output = v["structured_output"].take();
    if output.is_null() {
        return Err("Claude chưa trả về đề đúng dạng, hãy thử lại".into());
    }
    let count = |k: &str| v["usage"][k].as_i64().unwrap_or(0);
    Ok(Reply {
        output,
        input_tokens: count("input_tokens") + count("cache_creation_input_tokens") + count("cache_read_input_tokens"),
        output_tokens: count("output_tokens"),
    })
}

#[cfg(test)]
mod tests {
    use super::read;

    #[test]
    fn reads_output_and_errors() {
        let ok = read(br#"{"is_error":false,"structured_output":{"a":1},"usage":{"input_tokens":2,"cache_creation_input_tokens":10,"output_tokens":5}}"#).ok().unwrap();
        assert_eq!((ok.output["a"].as_i64(), ok.input_tokens, ok.output_tokens), (Some(1), 12, 5));
        assert!(read(br#"{"is_error":true,"result":"Not logged in"}"#).err().unwrap().contains("Not logged in"));
        assert!(read(br#"{"is_error":false,"result":"text"}"#).is_err());
        assert!(read(b"").is_err());
    }
}
