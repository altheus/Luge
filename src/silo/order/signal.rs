//! Preserve the original report separately from any server recipe.
//! No estimate here can change stream selection or the decoder payload.
use super::{SignalDelivery, SignalRate, SourceSignal, Value};

fn number(text: &str) -> Option<u32> {
    if text.is_empty() || !text.bytes().all(|n| n.is_ascii_digit()) { return None }
    text.parse().ok().filter(|n| *n > 0)
}

fn parse(said: &Value) -> Option<SignalRate> {
    if said["variable_frame_rate"] == true || said["is_vfr"] == true
        || matches!(super::low(&said["frame_rate_mode"]).as_str(), "vfr" | "variable") {
        return Some(SignalRate::Variable)
    }
    let numeric;
    let value = match &said["frame_rate"] {
        Value::String(value) => value.trim(),
        Value::Number(n) => { numeric = n.to_string(); &numeric },
        _ => return None,
    };
    if value.len() > 32 { return None }
    if value.eq_ignore_ascii_case("vfr") || value.eq_ignore_ascii_case("variable") {
        return Some(SignalRate::Variable)
    }
    if let Some((a,b)) = value.split_once('/') {
        let (num,den) = (number(a)?,number(b)?);
        return (u64::from(num) <= 1000*u64::from(den)).then_some(SignalRate::Ratio(num,den))
    }
    if let Some((whole,fraction)) = value.split_once('.') {
        if fraction.is_empty() || whole.is_empty() || !value.bytes().all(|n| n.is_ascii_digit() || n==b'.') { return None }
        let digits = fraction.trim_end_matches('0');
        if digits.len() > 18 { return None }
        if !digits.is_empty() {
            let places = digits.len() as u8;
            let units: u64 = format!("{whole}{digits}").parse().ok()?;
            return (units > 0 && u128::from(units) <= 1000*10_u128.pow(places.into()))
                .then_some(SignalRate::Decimal { units, places })
        }
        return number(whole).filter(|n| *n <= 1000).map(|n| SignalRate::Ratio(n,1))
    }
    number(value).filter(|n| *n <= 1000).map(|n| SignalRate::Ratio(n,1))
}

fn original(source: &Value, track: &Value) -> Option<SignalRate> {
    use SignalRate::*;
    let (a,b) = (parse(source),parse(track));
    match (a,b) {
        (Some(Variable),_) | (_,Some(Variable)) => Some(Variable),
        // The plan uses a JSON number. The matching original video
        // track can give us the fraction from which it was rounded.
        (Some(Decimal {units,places}),Some(Ratio(n,d)))
            if (units as f64 / 10_f64.powi(places.into()) - f64::from(n) / f64::from(d)).abs() <= 0.0005 => b,
        _ => a.or(b),
    }
}

fn raster(data: &Value) -> Option<(u32, u32)> {
    let dimension = |name: &str| u32::try_from(data[name].as_u64()?).ok().filter(|n| *n > 0);
    Some((dimension("width")?, dimension("height")?))
}

pub(super) fn source(plan: &Value, file: &Value) -> SourceSignal {
    let track = &file["video_tracks"][0];
    let source = original(&plan["source"], track);
    // A height inferred from a resolution class can include letterboxing.
    // Only show a complete raster from a single report.
    let (width, height) = raster(track).or_else(|| raster(&plan["source"])).unwrap_or_default();
    let delivery = match plan["delivery"].as_str() {
        Some("original_http") => SignalDelivery::Direct,
        Some("server_remux_hls" | "server_remux_progressive") => SignalDelivery::Remux,
        Some("server_transcode_hls") => SignalDelivery::Transcode,
        _ => SignalDelivery::Unknown,
    };
    let stream = match delivery {
        SignalDelivery::Direct => source,
        SignalDelivery::Remux | SignalDelivery::Transcode => parse(&plan["effective_recipe"]),
        SignalDelivery::Unknown => None,
    };
    SourceSignal { delivery, source, stream, width, height }
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn signal_unknown_variable_and_decimal_reports_stay_distinct() {
        for bad in [json!(0),json!(-1),json!(""),json!("NaN"),json!("0/0"),json!("a/b"),
            json!("20.3.0"),json!("24000/0"),json!("1001"),json!(null),json!("1/2/3")] {
            assert_eq!(parse(&json!({"frame_rate":bad})),None);
        }
        let plan = json!({"frame_rate":23.976});
        let track = json!({"frame_rate":"24000/1001"});
        assert_eq!(original(&plan,&track),Some(SignalRate::Ratio(24000,1001)));
        assert_eq!(original(&plan,&json!({"frame_rate":"24/1"})),Some(SignalRate::Decimal {units:23976,places:3}));
        assert_eq!(original(&Value::Null,&track),Some(SignalRate::Ratio(24000,1001)));
        for flags in [json!({"is_vfr":true}),json!({"frame_rate":"VFR"}),json!({"frame_rate_mode":"variable"})] {
            assert_eq!(original(&plan,&flags),Some(SignalRate::Variable));
        }
    }
}
