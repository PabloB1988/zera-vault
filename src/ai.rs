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
