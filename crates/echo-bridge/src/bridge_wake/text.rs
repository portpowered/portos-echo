use super::Wake;

pub(crate) fn wake_text(wake: &Wake) -> String {
    match &wake.params {
        Some(params) => format!(
            "{}\n\nParameters (for you, never read aloud):\n```json\n{:#}\n```",
            wake.text,
            serde_json::Value::Object(params.clone())
        ),
        None => wake.text.clone(),
    }
}
