use super::{segment, Library};
use crate::runtime::client::{Error, Request, Result};
use serde_json::{json, Value};

pub(crate) struct Sharing {
    id: String,
    title: String,
    pub shared: bool,
    tag: String,
}

impl Sharing {
    pub fn title(&self) -> &str { &self.title }
}

impl Library {
    fn sharing_owner(&self) -> Option<&str> {
        let fields = self.who.fields();
        if self.who.temporary() || fields["profileIsChild"] != false { return None }
        fields["profileId"].as_str().filter(|id| !id.is_empty())
    }

    pub(crate) async fn collection_sharing(&self, id: &str, current: &dyn Fn() -> bool) -> Result<Option<Sharing>> {
        let Some(profile) = self.sharing_owner() else { return Ok(None) };
        if id.is_empty() || id.contains(['/', '\\']) { return Ok(None) }
        let capability = Request::get("/collections/capabilities");
        let supported = self.client.request_when(&self.who,capability,current).await;
        match supported {
            Ok(data) if data["state"] == "available" && data["allowed"] == true && data["login_sharing"] == true => {}
            Ok(_) => return Ok(None),
            Err(error) if matches!(error.status(),Some(403 | 404)) => return Ok(None),
            Err(error) => return Err(error),
        }
        let request = Request::get(format!("/collections/{}",segment(id)));
        let reply = self.client.response(&self.who,&request,&|| !current()).await?;
        let data = request.json(&reply)?;
        if data["id"].as_str() != Some(id) || data["creator_profile_id"].as_str() != Some(profile) { return Ok(None) }
        let Some(shared) = data["is_shared"].as_bool() else { return Ok(None) };
        let Some(title) = data["name"].as_str().map(str::trim).filter(|s| !s.is_empty()) else { return Ok(None) };
        let mut tags = reply.heads.iter().filter(|(key,_)| key.eq_ignore_ascii_case("etag"));
        let Some((_,tag)) = tags.next() else { return Ok(None) };
        let tag = tag.trim();
        let opaque = tag.strip_prefix('"').and_then(|s| s.strip_suffix('"'));
        if tags.next().is_some() || !opaque.is_some_and(|s| !s.is_empty()
            && s.bytes().all(|b| b.is_ascii_graphic() && b != b'"')) { return Ok(None) }
        Ok(Some(Sharing { id:id.into(), title:title.into(), shared, tag:tag.into() }))
    }

    pub(crate) async fn share_collection(&self, version: &Sharing, shared: bool, current: &dyn Fn() -> bool) -> Result<()> {
        if self.sharing_owner().is_none() || version.shared == shared { return Err(Error::Changed) }
        let path = format!("/collections/{}",segment(&version.id));
        let request = Request::write("PATCH",path,Some(&json!({"is_shared":shared})))
            .if_match(&version.tag).without_replay();
        let result = self.client.request_when(&self.who,request,current).await?;
        if result["id"].as_str() == Some(version.id.as_str()) && result["is_shared"] == Value::Bool(shared)
            && result["creator_profile_id"].as_str() == self.sharing_owner() { Ok(()) } else { Err(Error::invalid()) }
    }
}
