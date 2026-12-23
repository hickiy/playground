use std::{net::Ipv4Addr, sync::Arc};

use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
    task::JoinHandle,
};
use tracing::info;

use crate::EngineError;

const PAC_CONTENT_TYPE: &str = "application/x-ns-proxy-autoconfig";

pub fn generate_pac_script(http_port: u16, whitelist: &[String]) -> String {
    let mut conditions = Vec::new();
    for item in whitelist {
        let item = item.trim();
        if item.is_empty() {
            continue;
        }
        if item.eq_ignore_ascii_case("<local>") {
            conditions.push("isPlainHostName(host)".to_owned());
        } else {
            conditions.push(format!(
                "shExpMatch(host, {})",
                js_string(&item.to_lowercase())
            ));
        }
    }

    let proxy = format!("PROXY 127.0.0.1:{http_port}");
    let mut script =
        String::from("function FindProxyForURL(url, host) {\n  host = host.toLowerCase();\n");
    if !conditions.is_empty() {
        script.push_str(&format!(
            "  if ({}) return \"{proxy}\";\n",
            conditions.join(" || ")
        ));
    }
    script.push_str("  return \"DIRECT\";\n}\n");
    script
}

fn js_string(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    escaped.push('"');
    for ch in value.chars() {
        match ch {
            '\\' => escaped.push_str("\\\\"),
            '"' => escaped.push_str("\\\""),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            ch if ch.is_control() => {
                let mut buf = [0u16; 2];
                for unit in ch.encode_utf16(&mut buf) {
                    escaped.push_str(&format!("\\u{unit:04x}"));
                }
            }
            ch => escaped.push(ch),
        }
    }
    escaped.push('"');
    escaped
}

pub struct RunningPacServer {
    port: u16,
    task: JoinHandle<()>,
}

impl RunningPacServer {
    pub fn url(&self) -> String {
        format!("http://127.0.0.1:{}/proxy.pac", self.port)
    }

    pub fn port(&self) -> u16 {
        self.port
    }

    pub async fn stop(self) {
        self.task.abort();
        let _ = self.task.await;
        info!(port = self.port, "本地 PAC 服务已停止");
    }
}

pub async fn start_pac_server(script: String) -> Result<RunningPacServer, EngineError> {
    let listener = TcpListener::bind((Ipv4Addr::LOCALHOST, 0))
        .await
        .map_err(|err| EngineError::Pac(format!("启动本地 PAC 服务失败: {err}")))?;
    let port = listener
        .local_addr()
        .map_err(|err| EngineError::Pac(format!("获取本地 PAC 服务地址失败: {err}")))?
        .port();
    let body = Arc::new(script);

    let task = tokio::spawn(async move {
        loop {
            let Ok((mut stream, _)) = listener.accept().await else {
                break;
            };
            let body = Arc::clone(&body);
            tokio::spawn(async move {
                let mut request = [0u8; 1024];
                let _ = stream.read(&mut request).await;
                let response = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: {PAC_CONTENT_TYPE}\r\nCache-Control: no-cache, no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(response.as_bytes()).await;
                let _ = stream.shutdown().await;
            });
        }
    });

    info!(port, "本地 PAC 服务已启动");
    Ok(RunningPacServer { port, task })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn generates_whitelist_pac_with_rules_proxied_and_direct_fallback() {
        let script = generate_pac_script(
            1080,
            &[
                "*.example.com".to_owned(),
                "example.org".to_owned(),
                "<local>".to_owned(),
            ],
        );
        assert!(script.contains(
            "if (shExpMatch(host, \"*.example.com\") || shExpMatch(host, \"example.org\") || isPlainHostName(host)) return \"PROXY 127.0.0.1:1080\";"
        ));
        assert!(script.contains("return \"DIRECT\";"));
        assert!(
            script.find("return \"PROXY 127.0.0.1:1080\";") < script.find("return \"DIRECT\";")
        );
    }

    #[test]
    fn empty_whitelist_connects_directly() {
        let script = generate_pac_script(1080, &[]);
        assert!(!script.contains("if ("));
        assert!(!script.contains("PROXY 127.0.0.1:1080"));
        assert!(script.contains("return \"DIRECT\";"));
    }

    #[test]
    fn escapes_whitelist_patterns_in_pac_script() {
        let script = generate_pac_script(1080, &["evil\"; alert(1); //".to_owned()]);
        assert!(script.contains(r#"shExpMatch(host, "evil\"; alert(1); //")"#));
        assert!(!script.contains("host, \"evil\";"));
    }

    #[tokio::test]
    async fn serves_pac_and_releases_port_on_stop() {
        let script = generate_pac_script(1080, &["localhost".to_owned()]);
        let server = start_pac_server(script.clone()).await.unwrap();
        let port = server.port();
        let url = server.url();
        assert_eq!(url, format!("http://127.0.0.1:{port}/proxy.pac"));

        let response = reqwest::get(&url).await.unwrap();
        assert_eq!(response.status().as_u16(), 200);
        assert!(
            response.headers()["content-type"]
                .to_str()
                .unwrap()
                .contains("proxy-autoconfig")
        );
        assert_eq!(response.text().await.unwrap(), script);

        server.stop().await;
        std::net::TcpListener::bind((Ipv4Addr::LOCALHOST, port)).unwrap();
    }
}
