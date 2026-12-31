use super::*;
use spool_handoff::Secret;

pub(super) fn protocol() -> &'static str {"silo.room.v2"}

pub(super) fn code() -> &'static str {"ABCDEFGHJKLMNPQRSTUVWXYZ23456789"}

pub(super) fn valid_code(s: &str) -> bool { s.len() == 8 && s.chars().all(|c|code().contains(c)) }

pub(super) fn id(v: &Value) -> String { v.as_str().map(str::to_owned).or_else(||v.as_u64().map(|n|n.to_string())).unwrap_or_default() }

pub(super) fn number(v: &Value) -> Option<String> { let s = id(v); s.parse::<u64>().ok().filter(|n|*n>0 && n.to_string() == s).map(|_|s) }

pub(super) fn available(c: &Value) -> bool { c["allowed"] == true && c["state"] == "available" && c["socket_protocol"] == protocol() && c["connection_replaced"] == true }

pub(super) fn host(r: &Value) -> bool { r["self_role"] == "host" && r["self_can_manage_room"] == true }

fn token(s: &str) -> bool { !s.is_empty() && s.len() <= 8192 && s.bytes().all(|b|b.is_ascii_alphanumeric()||b"-_".contains(&b)) }
pub(super) struct Room { pub view: Value, proof: String, path: String }

impl Room {
    pub fn read(data: Value, expected: Option<&str>) -> Result<Self> {
        let r = &data["room"];
        let key = r["room_id"].as_str().filter(|s|token(s) && expected.is_none_or(|old|old == *s)).ok_or(LOST)?;
        let proof = data["room_access_token"].as_str().filter(|s|crate::silo::token(s)).ok_or(DENIED)?;
        let mut room = Self { view: Value::Null, proof: proof.into(), path: format!("/rooms/{key}") };
        room.update(r)?;
        Ok(room)
    }

    pub fn update(&mut self, r: &Value) -> Result<()> {
        if self.path != format!("/rooms/{}", r["room_id"].as_str().unwrap_or_default()) || !valid_code(&id(&r["code"])) { return Err(LOST) }
        if r["phase"] == "ended" { return Err(CLOSED) }
        if !matches!(r["phase"].as_str(), Some("playing"|"lobby")) || !matches!(r["self_role"].as_str(), Some("host"|"guest")) { return Err(DENIED) }
        let generation = r["generation"].as_u64().ok_or(LOST)?;
        let rev = r["selection_revision"].as_u64().ok_or(LOST)?;
        if generation<self.view["generation"].as_u64().unwrap_or(0) || rev<self.view["selection_revision"].as_u64().unwrap_or(0) { return Ok(()) }
        self.view = r.clone(); Ok(())
    }
    pub async fn change(&mut self, o: &Owner, method: &'static str, suffix: &str, data: Option<Value>) -> Result<()> {
        let raw = o.http(method, &format!("{}{suffix}", self.path), data, Some(&self.proof), 200).await?;
        let next = Self::read(raw, self.view["room_id"].as_str())?;
        self.update(&next.view)?;
        self.proof = next.proof; Ok(())
    }
    pub async fn close(&self, o: &Owner) -> Result<()> {
        if !host(&self.view) { return Err(DENIED) }
        o.http("DELETE", &self.path, None, Some(&self.proof), 204).await.map(|_|())
    }
}
pub(super) struct Link {
    socket: Socket, rx: mpsc::Receiver<Event>, tx: mpsc::Sender<Event>
}

impl Link {
    pub async fn connect(o: &Owner, r: &Room) -> Result<Self> {
        let ticket = o.http("POST", &format!("{}/ws-ticket", r.path), None, Some(&r.proof), 200).await?;
        let proof = ticket["ticket"].as_str().filter(|s|token(s)).ok_or(DENIED)?;
        if ticket["protocol"] != protocol() || ticket["expires_in"].as_u64().unwrap_or(0) == 0 || ticket["max_connection_seconds"].as_u64().unwrap_or(0) == 0 { return Err(DENIED) }
        let root = super::super::client::root(o.who.server()).map_err(|_|DENIED)?;
        let tail = root.strip_prefix("http").ok_or(DENIED)?;
        let address = Secret(format!("ws{tail}/api/v2/watch-together{}/ws", r.path));
        let (tx, rx) = mpsc::channel();
        let mut link = Self { socket: Socket::default(), tx, rx };
        link.order(Order::Open { key: 1, address, protocol: protocol(), ticket: Secret(proof.into()) }); Ok(link)
    }

    fn order(&mut self, order: Order) {
        let tx = self.tx.clone();
        self.socket.order(order, Arc::new(move |e| { let _ = tx.send(e); }));
    }

    pub fn send(&mut self, msg: Value) { self.order(Order::Send(1, msg)) }

    pub fn next(&self) -> Option<Event> { self.rx.try_recv().ok() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn receipt_and_snapshot_cannot_change_rooms_or_roll_back_selection() {
        let mut v = json!({"room_id":"one","self_role":"host","self_can_manage_room":true,
            "code":"ABCDEFGH","phase":"playing","generation":7,"selection_revision":4,"selected_file_id":"7"});
        let data = json!({"room":v,"room_access_token":"proof"});
        assert!(Room::read(data.clone(),Some("two")).is_err());
        let mut room = Room::read(data,Some("one")).unwrap();
        v["generation"]=6.into();
        v["selected_file_id"]=8.into();
        room.update(&v).unwrap();
        assert_eq!(id(&room.view["selected_file_id"]),"7");
        v["generation"]=8.into();
        room.update(&v).unwrap();
        assert_eq!(number(&room.view["selected_file_id"]).as_deref(),Some("8"));
        v["room_id"]="../other".into();
        assert!(room.update(&v).is_err());
        assert!(!valid_code("ABCD01IO"));
    }

    #[test]
    fn disabled_capability_and_guest_management_fail_closed() {
        let mut caps = json!({"state":"available","allowed":false,"socket_protocol":"silo.room.v2",
            "connection_replaced":true});
        assert!(!available(&caps));
        caps["allowed"]=true.into();
        assert!(available(&caps));
        assert!(!host(&json!({"self_role":"guest","self_can_manage_room":true})));
    }
}

#[cfg(test)]
pub(super) fn offline() -> Link {
    let (tx, rx) = mpsc::channel();
    Link { socket: Socket::default(), tx, rx }
}
