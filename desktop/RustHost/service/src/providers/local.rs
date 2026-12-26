//! Trusted, locally configured external programs. Document contents are sent
//! only through stdin; no command is constructed from a paragraph.
use std::{process::Stdio, time::Duration};

use anyhow::{Result, ensure};
use serde_json::{Value, json};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    process::Command,
};

use super::{
    MAX_REPLY_BYTES,
    reply::{Failure, Reply},
};

pub(super) struct Program {
    args: Vec<String>,
    post: Option<Vec<String>>,
    timeout: Duration,
    claude: bool,
}

impl Program {
    pub fn cli(detail: &Value) -> Result<Self> {
        fn split(raw: &str) -> Result<Vec<String>> {
            let parts = shlex::split(raw).unwrap_or_default();
            ensure!(
                parts.first().is_some_and(|s| !s.is_empty())
                    && !parts.iter().any(|arg| arg.contains('\0')),
                "请检查翻译命令与引号。"
            );
            Ok(parts)
        }
        let args = split(detail["clitranslator_command"].as_str().unwrap_or_default())?;
        let post = detail["clitranslator_postprocess_command"]
            .as_str()
            .map(split)
            .transpose()?;
        let timeout = detail["clitranslator_timeout"].as_u64().unwrap_or(60);
        ensure!(
            (1..=300).contains(&timeout),
            "翻译命令超时需设为 1–300 秒。"
        );
        Ok(Self {
            args,
            post,
            timeout: Duration::from_secs(timeout),
            claude: false,
        })
    }

    pub fn claude(detail: &Value, model: &str) -> Result<Self> {
        let path = detail["claude_code_path"].as_str().unwrap_or("claude");
        ensure!(
            !path.trim().is_empty() && !path.contains('\0'),
            "请检查 Claude Code 的安装路径。"
        );
        ensure!(
            !model.is_empty() && !model.starts_with('-') && !model.contains(char::is_control),
            "请选择有效的 Claude Code 模型。"
        );
        let args = [
            path,
            "-p",
            "--model",
            model,
            "--max-turns",
            "1",
            "--input-format",
            "stream-json",
            "--output-format",
            "stream-json",
            "--verbose",
            "--tools",
            "",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        Ok(Self {
            args,
            post: None,
            timeout: Duration::from_secs(120),
            claude: true,
        })
    }

    pub fn scope(&self) -> String {
        json!([self.args, self.post]).to_string()
    }

    pub async fn translate(&self, text: &str) -> Result<Reply, Failure> {
        let mut data = if self.claude {
            let value = json!({"type":"user","message":{"role":"user", "content":text}});
            format!("{value}\n").into_bytes()
        } else {
            text.as_bytes().to_vec()
        };
        data = self.run(&self.args, &data).await?;
        if let Some(args) = &self.post {
            data = self.run(args, &data).await?;
        }
        let text = std::str::from_utf8(&data).map_err(|_| Failure::Invalid)?;
        if self.claude {
            return claude_response(text);
        }
        Ok(Reply::text(text))
    }

    async fn run(&self, args: &[String], input: &[u8]) -> Result<Vec<u8>, Failure> {
        let mut command = Command::new(&args[0]);
        command
            .args(&args[1..])
            .kill_on_drop(true)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null());
        if self.claude {
            command.env_remove("ANTHROPIC_API_KEY");
        }
        #[cfg(windows)]
        command.creation_flags(0x08000000); // CREATE_NO_WINDOW

        // A desktop worker already belongs to a process tree managed by
        // the controller. Standalone text clients must own their own tree
        // so a command's descendants cannot outlive cancellation or EOF.
        let (mut child, _tree) = if brayer::engine::translator::is_desktop() {
            (command.spawn().map_err(|_| Failure::Command)?, None)
        } else {
            let (child, tree) =
                crate::control::ProcessTree::spawn(&mut command).map_err(|_| Failure::Command)?;
            (child, Some(tree))
        };
        let mut stdin = child.stdin.take().ok_or(Failure::Command)?;
        let mut stdout = child
            .stdout
            .take()
            .ok_or(Failure::Command)?
            .take(MAX_REPLY_BYTES as u64 + 1);
        // Drain while writing so neither pipe can deadlock on a large input.
        let operation = async {
            let sender = async move {
                stdin.write_all(input).await.map_err(|_| Failure::Command)?;
                drop(stdin);
                Ok(())
            };
            let receiver = async {
                let mut output = Vec::new();
                stdout
                    .read_to_end(&mut output)
                    .await
                    .map_err(|_| Failure::Command)?;
                if output.len() > MAX_REPLY_BYTES {
                    return Err(Failure::Invalid);
                }
                Ok(output)
            };
            let wait = async {
                if child.wait().await.map_err(|_| Failure::Command)?.success() {
                    Ok(())
                } else {
                    Err(Failure::Command)
                }
            };
            let (_, output, _) = tokio::try_join!(sender, receiver, wait)?;
            Ok(output)
        };
        tokio::time::timeout(self.timeout, operation)
            .await
            .map_err(|_| Failure::Timeout)?
    }
}

fn claude_response(text: &str) -> Result<Reply, Failure> {
    let mut translated = String::new();
    let mut result = Value::Null;
    for line in text.lines() {
        let Ok(chunk) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        match chunk["type"].as_str() {
            Some("assistant") => {
                if let Some(parts) = chunk["message"]["content"].as_array() {
                    for p in parts.iter().filter(|p| p["type"] == "text") {
                        translated.push_str(p["text"].as_str().unwrap_or(""));
                    }
                }
            }
            Some("text") => translated.push_str(chunk["text"].as_str().unwrap_or("")),
            Some("result") if chunk["is_error"] == true => {
                return Ok(Reply::observed(Err(Failure::Command), &chunk));
            }
            Some("result") => result = chunk,
            _ => {}
        }
    }
    if translated.trim().is_empty() {
        translated = result["result"].as_str().unwrap_or_default().to_owned();
    }
    Ok(Reply::observed(Ok(&translated), &result))
}
