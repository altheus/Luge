use super::*;
use crate::silo::Access;

const PROVIDERS: &str = "/auth/providers";
const NETWORK: &str = "/auth/network/:id/sign-in";

fn safe(name: &str) -> bool {
    !name.is_empty() && name.trim() == name && name.chars().count() <= 48 &&
        !name.chars().any(|c| c.is_control() || matches!(c, '\u{061c}' | '\u{200b}'..='\u{200f}' |
            '\u{2028}'..='\u{202e}' | '\u{2060}'..='\u{206f}' | '\u{feff}'))
}

fn visible(name: &str) -> bool {
    safe(name) && !name.chars().any(|c| matches!(c,
        '\u{ad}' | '\u{34f}' | '\u{115f}'..='\u{1160}' | '\u{17b4}'..='\u{17b5}' |
        '\u{180b}'..='\u{180f}' | '\u{2800}' | '\u{3164}' | '\u{fe00}'..='\u{fe0f}' |
        '\u{ffa0}' | '\u{fff0}'..='\u{fffb}' | '\u{1bca0}'..='\u{1bca3}' |
        '\u{1d173}'..='\u{1d17a}' | '\u{e0000}'..='\u{e0fff}'))
}

fn account_name(name: &str) -> &str {
    if visible(name) { name } else {
        crate::localize::device().word(crate::localize::Key::LugeUnnamedAccount)
    }
}

fn provider(item: &Value) -> Option<Value> {
    let id = word(item, "installation_id")?;
    let name = word(item, "display_name")?;
    let key = word(item, "id")?;
    if item["mode"] != "network" || !visible(name) || !visible(key) || id.len() > 19 ||
        id.starts_with('0') || !id.bytes().all(|c| c.is_ascii_digit()) ||
        item["network_sign_in_path"] != format!("/api/v2/auth/network/{id}/sign-in") { return None; }
    Some(json!({"installation":id,"name":name,"id":key}))
}

impl Client<'_> {
    pub(super) fn providers(&self) -> Result<Value> {
        if !https(self.server) { return Ok(json!([])); }
        let answer = self.request(PROVIDERS, Request::Get)?;
        let items = answer["items"].as_array().ok_or_else(|| Failure::invalid(PROVIDERS))?;
        let options: Vec<_> = items.iter().filter_map(provider).take(16).collect();
        Ok(Value::Array(options.into_iter().filter(|p| items.iter().filter(|i|
            i["installation_id"] == p["installation"] || i["id"] == p["id"]).count() == 1).collect()))
    }

    pub(super) fn network_login(&self, selected: Value) -> Result<Value> {
        let options = self.providers()?;
        let offered = options.as_array().and_then(|v| v.iter().find(|p| **p == selected))
            .ok_or_else(|| Failure::invalid(NETWORK))?;
        let route = format!("/auth/network/{}/sign-in", offered["installation"].as_str().unwrap());
        let reply = self.json(NETWORK, &route, Request::Post(json!({})), Access::Public)?;
        let user = &reply["user"];
        if !word(user,"id").is_some_and(visible) || !word(user,"username").is_some_and(safe)
            || !word(&reply,"refresh_token").is_some_and(crate::silo::token)
            || !reply["tokens"].is_null() || !reply["profile_id"].is_null() || !reply["profile_token"].is_null()
            || !user["impersonation"].is_null() || !matches!(user["password_change_required"],Value::Null | Value::Bool(false))
            || !matches!(reply["temporary"],Value::Null | Value::Bool(false)) {
            if let Some(access) = word(&reply,"access_token")
                .or_else(|| word(&reply["tokens"],"access_token"))
                .filter(|v| crate::silo::token(v)) {
                let _ = self.sign_out(access.into(), None, false);
            }
            return Err(Failure::invalid(NETWORK));
        }
        let mut grant = self.session(NETWORK, &reply, "")?;
        grant["username"] = account_name(user["username"].as_str().unwrap()).into();
        Ok(grant)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::silo::http::Answer;
    use std::cell::Cell;

    fn item() -> Value {
        json!({"mode":"network","id":"plugin:5:lan","installation_id":"5","display_name":"Example",
            "network_sign_in_path":"/api/v2/auth/network/5/sign-in"})
    }

    #[test]
    fn only_a_matching_local_numeric_installation_is_eligible() {
        for path in ["https://other.test/api/v2/auth/network/5/sign-in","/api/v2/auth/network/6/sign-in",
            "/api/v2/auth/network/5/sign-in?name=other","/api/v2/auth/network/../sign-in"] {
            let mut row = item();
            row["network_sign_in_path"] = path.into();
            assert!(provider(&row).is_none());
        }
        let mut row = item();
        row["mode"] = "oauth".into();
        assert!(provider(&row).is_none());
        let client = Client {server:"http://example.test",send:&|_,_,_,_| panic!("unencrypted")};
        assert_eq!(client.providers().ok(),Some(json!([])));
    }

    #[test]
    fn network_post_is_public_once_and_requires_the_returned_account() {
        for case in ["changed","absent","unnamed","temporary","profile","nested","valid"] {
            let calls = Cell::new(0);
            let send = |method: &str,url: &str,heads: &str,body: &str| {
                let n = calls.get();
                calls.set(n+1);
                let mut status = 200;
                let data = match n {
                    0 => {
                        assert!(method=="GET" && url=="https://example.test/m/api/v2/auth/providers");
                        let mut row = item();
                        if case=="changed" { row["display_name"]="Changed".into(); }
                        if case=="absent" {json!({})} else {json!({"items":[row]})}
                    }
                    1 => {
                        assert!(method=="POST" && url=="https://example.test/m/api/v2/auth/network/5/sign-in" && body=="{}");
                        assert!(!heads.contains("Authorization") && !heads.contains("Profile"));
                        let mut value = json!({"user":{"id":"b","username":"Second"},"access_token":"sample","refresh_token":"next"});
                        match case {
                            "unnamed" => value["user"]["username"]=Value::Null,
                            "nested" => value=json!({"tokens":value}),
                            "temporary" => value["temporary"]=true.into(),
                            "profile" => value["profile_id"]="p".into(),
                            _ => {}
                        }
                        value
                    }
                    2 => {
                        assert!(method=="POST" && url.ends_with("/api/v2/auth/logout"));
                        status = 204;
                        Value::Null
                    }
                    _ => panic!("unexpected retry"),
                };
                Some(Answer{status,heads:vec![],body:data.to_string().into_bytes()})
            };
            let client = Client{server:"https://example.test/m",send:&send};
            let result = client.network_login(provider(&item()).unwrap());
            assert_eq!(result.is_ok(),case=="valid");
            assert_eq!(calls.get(),match case {"changed"|"absent"=>1,"valid"=>2,_=>3});
        }
    }
}

#[test]
fn invisible_names_get_a_readable_account_label() {
    for name in ["\u{3164}", "\u{2800}", "\u{ad}", "Name\u{ad}", "\u{fe0f}"] {
        assert_eq!(account_name(name),"Unnamed account");
    }
    assert_eq!(account_name("שירה"),"שירה");
}
