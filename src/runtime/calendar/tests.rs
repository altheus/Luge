use super::*;

fn send(calendar: &mut Calendar, mut event: Value) -> Vec<Value> {
    event["today"] = json!("2024-02-29");
    calendar.handle(&event)
}

fn show(calendar: &mut Calendar) -> Vec<Value> {
    send(calendar, json!({"op":"show", "before":"home"}))
}

fn success(ticket: u64) -> Value {
    json!({"op":"reply", "ticket":ticket, "days":[{"date":"2024-02-29", "items":[{
        "contentId":"e", "type":"Episode", "title":"Series", "seriesId":"s",
        "episodeTitle":"Extra", "airDate":"2024-03-01", "seasonNumber":0,
        "episodeNumber":2, "watched":false, "airTime":"8 pm", "badges":["season_finale"]
    }]}]})
}

#[test]
fn leap_day_and_special_keep_local_group_and_release_identity() {
    let mut c = Calendar::default();
    let load = show(&mut c);
    assert_eq!(load.len(), 2);
    assert_eq!(load[0]["op"], "draw");
    assert_eq!(load[1], json!({"op":"fetch","ticket":1,"start":"2024-02-26",
                              "end":"2024-03-03","filter":"all"}));
    let data = &load[0]["data"];
    assert_eq!(data["busy"], true);
    assert_eq!(data["today"], false);
    assert_eq!(data["month"], "February 2024");
    assert_eq!(data["heading"], "");
    assert_eq!(data["days"].as_array().unwrap().len(), 7);
    assert_eq!(data["days"][3], json!({"what":"2024-02-29","name":"Thu",
                                      "number":"29","count":"—","on":true}));
    assert_eq!(data["filters"], json!([
        {"what":"following","label":"Following","on":false},
        {"what":"trending","label":"Trending","on":false},
        {"what":"all","label":"All","on":true}
    ]));
    let result = send(&mut c, success(1));
    assert_eq!(result.len(), 1);
    let data = &result[0]["data"];
    assert_eq!(data["busy"], false);
    assert_eq!(data["days"][3]["count"], "1 title");
    assert_eq!(data["heading"], "Thursday, February 29");
    assert_eq!(data["cards"], json!([{
        "card":{"Id":"e","Type":"Episode","Name":"Extra","ProductionYear":2024,
                "ParentIndexNumber":0,"IndexNumber":2,"SeriesName":"Series",
                "SeriesId":"s","UserData":{"Played":false}},
        "marks":["8 Pm","Season Finale"]
    }]));
    assert!(send(&mut c, success(1)).is_empty());
}

#[test]
fn year_boundary_week_and_today_use_the_event_clock() {
    let mut c = Calendar::default();
    let load = c.handle(&json!({"op":"show","today":"2024-12-31","before":"home"}));
    assert_eq!(load[1]["start"], "2024-12-30");
    assert_eq!(load[1]["end"], "2025-01-05");
    assert_eq!(load[0]["data"]["month"], "January 2025");
    let next = c.handle(&json!({"op":"calWeek","arg":1,"today":"2025-01-01"}));
    assert_eq!(next[0]["data"]["today"], true);
    assert_eq!(next[0]["data"]["days"][0]["on"], true);
    assert_eq!(next[1]["start"], "2025-01-06");
    assert!(send(&mut c, success(1)).is_empty());
    let now = c.handle(&json!({"op":"calToday","today":"2025-01-01"}));
    assert_eq!(now[0]["data"]["days"][2]["on"], true);
    assert_eq!(now[0]["data"]["today"], false);
    assert_eq!(now[1]["start"], "2024-12-30");
}

#[test]
fn filter_change_back_and_menu_entry() {
    let mut c = Calendar::default();
    show(&mut c);
    let filter = json!({"op":"calFilter","arg":"following"});
    assert_eq!(send(&mut c, filter.clone())[1]["filter"], "following");
    assert!(send(&mut c, filter).is_empty());
    assert!(send(&mut c, success(1)).is_empty());
    assert_eq!(send(&mut c, json!({"op":"calDay","arg":"2024-03-01"})).len(), 1);
    send(&mut c, success(2));
    send(&mut c, json!({"op":"leave"}));
    let back = send(&mut c, json!({"op":"show","before":"series"}));
    assert_eq!(back[0]["data"]["days"][4]["on"], true);
    assert_eq!(back[0]["data"]["busy"], false);
    assert_eq!(back[1]["filter"], "following");
    let menu = show(&mut c);
    assert_eq!(menu[0]["data"]["days"][3]["on"], true);
    assert_eq!(menu[1]["filter"], "all");
}

#[test]
fn retry_keeps_error_until_success_and_refresh_failure_keeps_cards() {
    let mut c = Calendar::default();
    show(&mut c);
    let fail = send(&mut c, json!({"op":"reply","ticket":1,"error":""}));
    assert_eq!(fail[0]["data"]["error"], "Something went wrong.");
    let retry = send(&mut c, json!({"op":"calRetry"}));
    assert_eq!(retry[0]["data"]["error"], "Something went wrong.");
    assert_eq!(retry[0]["data"]["busy"], true);
    assert!(send(&mut c, json!({"op":"calRetry"})).is_empty());
    let loaded = send(&mut c, success(2));
    assert_eq!(loaded[0]["data"]["error"], "");
    let refresh = send(&mut c, json!({"op":"show","before":"film"}));
    assert_eq!(refresh[0], loaded[0]);
    let fail = send(&mut c, json!({"op":"reply","ticket":3,"error":""}));
    assert_eq!(fail[0], json!({"op":"notice","words":"Couldn't load the release calendar."}));
    assert_eq!(fail[1], loaded[0]);
}

#[test]
fn navigation_and_forget_retire_requests_and_clear_viewer_data() {
    let mut c = Calendar::default();
    show(&mut c);
    send(&mut c, json!({"op":"leave"}));
    assert!(send(&mut c, success(1)).is_empty());
    let back = send(&mut c, json!({"op":"show","before":"film"}));
    assert_eq!(back[1]["ticket"], 2);
    assert_eq!(back[0]["data"]["busy"], true);
    send(&mut c, success(2));
    show(&mut c);
    send(&mut c, json!({"op":"forget"}));
    let fresh = show(&mut c);
    assert_eq!(fresh[1]["ticket"], 4);
    assert_eq!(fresh[0]["data"]["days"][3]["count"], "—");
    assert!(send(&mut c, success(3)).is_empty());
    let done = send(&mut c, json!({"op":"reply","ticket":4,"days":[]}));
    assert_eq!(done[0]["data"]["cards"], json!([]));
    assert!(send(&mut c, json!({"op":"reply","ticket":3,"error":"late"})).is_empty());
    assert_eq!(show(&mut c)[0]["data"]["cards"], json!([]));
}

#[test]
fn movie_order_art_and_filter_refresh() {
    let mut c = Calendar::default();
    show(&mut c);
    let load = send(&mut c, json!({"op":"reply","ticket":1,"days":[{
        "date":"2024-02-29", "items":[
            {"type":"movie","contentId":"b","title":"B","posterUrl":"art",
             "posterThumbhash":"hash","airDate":"2024-02-29","watched":true,"badges":[]},
            {"type":"movie","contentId":"a","title":"A","watched":false,"badges":[]}
        ]
    }]}));
    let data = &load[0]["data"];
    assert_eq!(data["days"][3]["count"], "2 titles");
    assert_eq!(data["cards"][0], json!({
        "card":{"Type":"Movie","Id":"b","Name":"B","PosterUrl":"art","PosterThumbhash":"hash",
                "ProductionYear":2024,"UserData":{"Played":true}}, "marks":[]
    }));
    assert_eq!(data["cards"][1]["card"]["Id"], "a");
    let change = send(&mut c, json!({"op":"calFilter","arg":"trending"}));
    assert_eq!(change[0]["data"]["cards"], json!([]));
    assert_eq!(change[0]["data"]["days"][3]["count"], "2 titles");
    let fail = send(&mut c, json!({"op":"reply","ticket":2,"error":"Try again."}));
    assert_eq!(fail[0]["data"]["error"], "Try again.");
}
