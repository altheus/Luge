//! LG's private recogniser. Only the community player can try it.
//! A refusal returns control to the pages and their keyboard fallback.
use super::{ls2, sound_watch::SubPoll, system_locale};

pub(super) fn hear(say: &mut dyn FnMut(Option<&str>) -> bool) -> bool {
    const URI: &str = "luna://com.webos.service.voiceconductor/system/recognizeVoiceWithDetails";
    // As the television's own menus are.
    let language = match system_locale() {
        plx_os::tv::LocaleReply::Reply(raw) => serde_json::from_str::<serde_json::Value>(&raw).ok()
            .and_then(|v| Some(v["settings"]["localeInfo"]["locales"]["UI"].as_str()?.to_owned())),
        _ => None,
    }.unwrap_or_else(|| "en-US".into());
    let ask = serde_json::json!({ "subscribe": true, "language": language, "runVoiceUi": false }).to_string();
    let Ok((line, first)) = ls2::subscription::Subscription::start(
        URI, &ask, std::time::Duration::from_secs(5),
        #[cfg(feature = "devtriggers")] None,
    ) else { return false };
    let (mut news, mut ticket) = (Some(first), None);
    loop {
        if let Some(text) = &news {
            let answer: serde_json::Value = serde_json::from_str(text).unwrap_or_default();
            if let Some(t) = answer.get("voiceTicket") { ticket = Some(t.clone()) }
            if answer["event"] == "sessionEnd" { ticket = None }
        }
        if !say(news.as_deref()) { break }
        news = match line.poll() {
            SubPoll::Message(text) => Some(text),
            SubPoll::Closed => break,
            SubPoll::Idle => { std::thread::sleep(std::time::Duration::from_millis(20)); None }
        };
    }
    // It would go on listening.
    if let Some(ticket) = ticket {
        let _ = ls2::call_once("luna://com.webos.service.voiceconductor/cancelRecognition",
            &serde_json::json!({ "voiceTicket": ticket }).to_string());
    }
    true
}
