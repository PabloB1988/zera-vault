use std::io::{BufRead, BufReader};
use std::process::Command;
use std::time::Duration;

const AI_KEY_SERVICE: &str = "obsidian-rebuilt-omniroute";
const AI_KEY_ACCOUNT: &str = "api-key";

pub fn keychain_get() -> Result<Option<String>, String> {
    let output = Command::new("security")
        .args([
            "find-generic-password",
            "-s",
            AI_KEY_SERVICE,
            "-a",
            AI_KEY_ACCOUNT,
            "-w",
        ])
        .output()
        .map_err(|err| format!("No se pudo leer el Llavero: {}", err))?;

    if output.status.success() {
        let key = String::from_utf8_lossy(&output.stdout).trim().to_string();
        Ok(if key.is_empty() { None } else { Some(key) })
    } else {
        Ok(None)
    }
}

pub fn keychain_set(key: &str) -> Result<(), String> {
    let status = Command::new("security")
        .args([
            "add-generic-password",
            "-U",
            "-s",
            AI_KEY_SERVICE,
            "-a",
            AI_KEY_ACCOUNT,
            "-w",
            key,
        ])
        .status()
        .map_err(|err| format!("No se pudo escribir en el Llavero: {}", err))?;

    if status.success() {
        Ok(())
    } else {
        Err("El Llavero rechazó la operación".to_string())
    }
}

pub fn keychain_delete() -> Result<(), String> {
    let status = Command::new("security")
        .args([
            "delete-generic-password",
            "-s",
            AI_KEY_SERVICE,
            "-a",
            AI_KEY_ACCOUNT,
        ])
        .status()
        .map_err(|err| format!("No se pudo borrar del Llavero: {}", err))?;

    if status.success() {
        Ok(())
    } else {
        Err("No había una clave guardada para borrar".to_string())
    }
}

pub fn call_ai(base_url: &str, api_key: &str, model: &str, prompt: &str) -> Result<String, String> {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(90))
        .timeout_write(Duration::from_secs(30))
        .build();

    let response = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {}", api_key))
        .set("Content-Type", "application/json")
        .send_json(ureq::json!({
            "model": model,
            "messages": [
                {
                    "role": "system",
                    "content": "Eres un asistente para preparar prédicas. Responde en español, sin emojis ni símbolos decorativos."
                },
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "max_tokens": 800,
            "temperature": 0.4
        }));

    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            let preview: String = body.chars().take(300).collect();
            return Err(format!("HTTP {}: {}", code, preview));
        }
        Err(err) => return Err(format!("Error de red: {}", err)),
    };

    let body = response
        .into_string()
        .map_err(|err| format!("No se pudo leer la respuesta: {}", err))?;
    let json: serde_json::Value =
        serde_json::from_str(&body).map_err(|err| format!("Respuesta inválida: {}", err))?;

    let content = json["choices"][0]["message"]["content"]
        .as_str()
        .or_else(|| json["choices"][0]["message"]["reasoning"].as_str())
        .unwrap_or("")
        .trim()
        .to_string();

    if content.is_empty() {
        let preview: String = body.chars().take(300).collect();
        Err(format!("La IA no devolvió texto: {}", preview))
    } else {
        Ok(content)
    }
}

fn stream_text(value: &serde_json::Value) -> Option<&str> {
    let choice = &value["choices"][0];
    choice["delta"]["content"]
        .as_str()
        .or_else(|| choice["delta"]["reasoning_content"].as_str())
        .or_else(|| choice["delta"]["reasoning"].as_str())
        .or_else(|| choice["message"]["content"].as_str())
        .or_else(|| choice["message"]["reasoning"].as_str())
        .or_else(|| choice["text"].as_str())
}

/// Consulta la API en modo streaming y entrega cada fragmento por `on_delta`.
/// Si el proveedor no responde con SSE, acepta también una respuesta JSON normal.
pub fn stream_ai(
    base_url: &str,
    api_key: &str,
    model: &str,
    prompt: &str,
    mut on_delta: impl FnMut(&str),
) -> Result<(), String> {
    let url = format!("{}/chat/completions", base_url.trim_end_matches('/'));
    let agent = ureq::AgentBuilder::new()
        .timeout_read(Duration::from_secs(90))
        .timeout_write(Duration::from_secs(30))
        .build();

    let response = agent
        .post(&url)
        .set("Authorization", &format!("Bearer {}", api_key))
        .set("Content-Type", "application/json")
        .set("Accept", "text/event-stream")
        .send_json(ureq::json!({
            "model": model,
            "messages": [
                {
                    "role": "system",
                    "content": "Eres un asistente para preparar prédicas. Responde en español, sin emojis ni símbolos decorativos."
                },
                {
                    "role": "user",
                    "content": prompt
                }
            ],
            "max_tokens": 800,
            "temperature": 0.4,
            "stream": true
        }));

    let response = match response {
        Ok(response) => response,
        Err(ureq::Error::Status(code, response)) => {
            let body = response.into_string().unwrap_or_default();
            let preview: String = body.chars().take(300).collect();
            return Err(format!("HTTP {}: {}", code, preview));
        }
        Err(err) => return Err(format!("Error de red: {}", err)),
    };

    let mut reader = BufReader::new(response.into_reader());
    let mut line = String::new();
    let mut raw = String::new();
    let mut saw_sse = false;
    let mut sent_any = false;

    loop {
        line.clear();
        let read = reader
            .read_line(&mut line)
            .map_err(|err| format!("No se pudo leer el stream: {}", err))?;
        if read == 0 {
            break;
        }

        let trimmed = line.trim_end_matches(['\r', '\n']);
        if let Some(data) = trimmed.strip_prefix("data:") {
            saw_sse = true;
            let data = data.trim();
            if data.is_empty() {
                continue;
            }
            if data == "[DONE]" {
                break;
            }
            if let Ok(value) = serde_json::from_str::<serde_json::Value>(data)
                && let Some(text) = stream_text(&value)
                && !text.is_empty()
            {
                on_delta(text);
                sent_any = true;
            }
        } else if !trimmed.is_empty() {
            raw.push_str(trimmed);
            raw.push('\n');
        }
    }

    if !saw_sse {
        let json: serde_json::Value =
            serde_json::from_str(&raw).map_err(|err| format!("Respuesta inválida: {}", err))?;
        if let Some(text) = stream_text(&json)
            && !text.is_empty()
        {
            on_delta(text);
            sent_any = true;
        }
    }

    if sent_any {
        Ok(())
    } else {
        Err("La IA no devolvió texto".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "llamada real a OmniRoute; usa la clave del Llavero"]
    fn omniroute_stream_smoke_test() {
        let key = keychain_get()
            .expect("keychain")
            .expect("guarda una clave en el Llavero antes de correr esta prueba");
        let mut text = String::new();
        stream_ai(
            "https://omni.palito-77-216-139-36.sslip.io/api/v1",
            &key,
            "auto/coding:free",
            "Responde solo: OK",
            |delta| text.push_str(delta),
        )
        .expect("stream");
        assert!(!text.trim().is_empty());
    }

    #[test]
    fn stream_text_reads_delta_and_non_stream_message() {
        let delta: serde_json::Value =
            serde_json::from_str(r#"{"choices":[{"delta":{"content":"Hola"}}]}"#).unwrap();
        assert_eq!(stream_text(&delta), Some("Hola"));

        let message: serde_json::Value =
            serde_json::from_str(r#"{"choices":[{"message":{"content":"Mundo"}}]}"#).unwrap();
        assert_eq!(stream_text(&message), Some("Mundo"));
    }
}
