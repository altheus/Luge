//! Page-level Arrange Home sequences. The catalog tests cover scoped
//! overrides, split reads and migration of saved layouts.
use super::Arrange;
use serde_json::{json, Value};

fn rails() -> Value {
    json!([
        {"id":"a","title":"A","items":[{}]},
        {"id":"empty","title":"Empty","items":[]},
        {"id":"b","title":"B","items":[{},{}]}
    ])
}

fn layout() -> Value {
    json!({"scoped":true,"rows":[
        {"id":"a","title":"A","position":0,"custom":false,"customized":false,"hidden":false},
        {"id":"b","title":"B","position":1,"custom":false,"customized":false,"hidden":true}
    ]})
}

fn send(page: &mut Arrange, mut e: Value) -> Vec<Value> {
    e["cached"] = rails();
    if e["local"].is_null() {
        e["local"] = json!({"order":[],"hidden":[]});
    }
    page.handle(&e)
}

fn reply(page: &mut Arrange, request: &Value, result: Value) -> Vec<Value> {
    send(
        page,
        json!({"op":"reply","ticket":request["ticket"],"result":result}),
    )
}

fn fail(page: &mut Arrange, request: &Value) -> Vec<Value> {
    send(
        page,
        json!({"op":"reply","ticket":request["ticket"],"error":true}),
    )
}

fn ready() -> Arrange {
    let mut page = Arrange::default();
    let show = send(&mut page, json!({"op":"show"}));
    reply(&mut page, &show[1], json!([{"id":7,"name":"Movies"}]));
    reply(&mut page, &show[2], layout());
    page
}

#[test]
fn home_and_library_messages_match_the_editor() {
    let mut page = Arrange::default();
    let show = send(&mut page, json!({"op":"show"}));
    let mut expected = json!({"op":"draw","data":{
        "pages":[], "title":"Home","about":"Show, hide or move Home rows.","rows":[],
        "message":"Loading Home sections...","notice":"",
        "note":"This layout follows your profile across devices."
    }});
    assert_eq!(
        show,
        vec![
            expected.clone(),
            json!({"op":"libraries","ticket":1}),
            json!({"op":"layout","ticket":2})
        ]
    );
    expected["data"]["pages"] = json!([{"name":"Home","on":true},{"name":"Movies","on":false}]);
    assert_eq!(
        reply(&mut page, &show[1], json!([{"id":7,"name":"Movies"}])),
        vec![expected.clone()]
    );
    expected["data"]["message"] = json!("No rows are available yet.");
    expected["data"]["rows"] = json!([
        {"id":"a","title":"A","shown":true,"detail":"1 item"},
        {"id":"b","title":"B","shown":false,"detail":"Hidden"}
    ]);
    assert_eq!(reply(&mut page, &show[2], layout()), vec![expected]);
    assert!(send(&mut page, json!({"op":"arrangeMove","arg":"a","by":-1})).is_empty());
    assert!(send(&mut page, json!({"op":"arrangeShow","arg":"absent"})).is_empty());
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    assert_eq!(library[1], json!({"op":"layout","library":7,"ticket":3}));
    assert_eq!(library[0]["data"]["title"], "Movies");
    assert_eq!(
        library[0]["data"]["about"],
        "Show, hide or move Recommended rows."
    );
    assert_eq!(
        library[0]["data"]["pages"],
        json!([{"name":"Home","on":false},{"name":"Movies","on":true}])
    );
    assert_eq!(
        reply(&mut page, &library[1], layout())[0]["data"]["rows"][0]["detail"],
        "Visible"
    );
    assert!(send(&mut page, json!({"op":"arrangePage","arg":1})).is_empty());
    let save = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    assert_eq!(save[1]["library"], 7);
}

#[test]
fn rapid_edits_save_against_the_previous_confirmation_then_reload() {
    let mut page = ready();
    let show = send(&mut page, json!({"op":"arrangeShow","arg":"b"}));
    assert_eq!(show[0]["data"]["rows"][1]["detail"], "2 items");
    assert_eq!(
        show[1],
        json!({"op":"save","ticket":3,"layout":layout(),"edit":{"hidden":{"b":false}}})
    );
    let moved = send(&mut page, json!({"op":"arrangeMove","arg":"b","by":-1}));
    assert_eq!(moved.len(), 1);
    assert_eq!(moved[0]["data"]["rows"][0]["id"], "b");
    let mut hide = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    assert_eq!(hide.len(), 1);
    assert_eq!(hide[0]["data"]["rows"][1]["shown"], false);
    assert_eq!(hide[0]["data"]["notice"], "Saving changes…");
    hide[0]["data"]["notice"] = json!("");
    let mut first = layout();
    first["rows"][1]["hidden"] = json!(false);
    let next = reply(
        &mut page,
        &show[1],
        json!({"outcome":"saved","rows":first["rows"]}),
    );
    assert_eq!(
        next,
        vec![
            json!({"op":"save","ticket":4,"layout":first,"edit":{"order":["b","a"],"hidden":{"a":true}}})
        ]
    );
    let mut saved = first;
    saved["rows"].as_array_mut().unwrap().swap(0, 1);
    saved["rows"][0]["position"] = json!(0);
    saved["rows"][1]["position"] = json!(1);
    saved["rows"][1]["hidden"] = json!(true);
    assert_eq!(
        reply(
            &mut page,
            &next[0],
            json!({"outcome":"saved","rows":saved["rows"]})
        ),
        hide
    );
    // A cold editor has only the server response, no optimistic rows.
    let mut restarted = Arrange::default();
    let reopen = send(&mut restarted, json!({"op":"show"}));
    reply(&mut restarted, &reopen[1], json!([{"id":7,"name":"Movies"}]));
    assert_eq!(reply(&mut restarted, &reopen[2], saved), hide);
}

#[test]
fn legacy_rails_keep_absent_ids_and_hidden_rows_across_reopening() {
    let mut page = Arrange::default();
    let show = send(&mut page, json!({"op":"show"}));
    reply(&mut page, &show[1], json!([{"id":7,"name":"Movies"}]));
    let local = json!({"order":["b","lost","a"],"hidden":["b"]});
    let load = reply(&mut page, &show[2], Value::Null);
    assert_eq!(load, vec![json!({"op":"rails","ticket":3})]);
    let draw = send(
        &mut page,
        json!({"op":"reply","ticket":3,"result":rails(),"local":local}),
    );
    assert_eq!(
        draw,
        vec![json!({"op":"draw","data":{
            "pages":[], "title":"Home","about":"Show, hide or move Home rows.",
            "rows":[{"id":"b","title":"B","shown":false,"detail":"2 items"},{"id":"a","title":"A","shown":true,"detail":"1 item"}],
            "message":"Home rows will appear here when they have titles.","notice":"",
            "note":"Your server doesn’t sync this layout. Changes stay on this TV."
        }})]
    );
    let moved = send(
        &mut page,
        json!({"op":"arrangeMove","arg":"b","by":1,"local":local}),
    );
    assert_eq!(
        moved[0],
        json!({"op":"local","value":{"order":["a","b","lost"],"hidden":["b"]}})
    );
    assert_eq!(moved[1]["data"]["rows"][0]["id"], "a");
    let edit = send(
        &mut page,
        json!({"op":"arrangeShow","arg":"b","local":moved[0]["value"]}),
    );
    assert_eq!(
        edit[0],
        json!({"op":"local","value":{"order":["a","b","lost"],"hidden":[]}})
    );
    assert_eq!(edit[1]["data"]["rows"][1]["shown"], true);
    let reopen = send(&mut page, json!({"op":"show"}));
    let load = reply(&mut page, &reopen[2], Value::Null);
    let again = send(
        &mut page,
        json!({"op":"reply","ticket":load[0]["ticket"],"result":rails(),"local":edit[0]["value"]}),
    );
    assert_eq!(again[0], edit[1]);
}

#[test]
fn failed_save_rereads_before_retry_and_discards_dependent_presses() {
    let mut page = ready();
    let hide = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    let recover = fail(&mut page, &hide[1]);
    assert_eq!(recover[0]["data"]["notice"], "Checking the last saved layout…");
    assert_eq!(recover[1], json!({"op":"layout","ticket":4}));
    let checking = send(&mut page, json!({"op":"arrangeMove","arg":"a","by":1}));
    assert_eq!(checking.len(), 1);
    assert_eq!(checking[0]["data"]["notice"], "Checking the last saved layout…");
    assert_eq!(checking[0]["data"]["rows"][0]["id"], "a");
    let mut actual = layout();
    actual["scoped"] = json!(false);
    actual["rows"][1]["hidden"] = json!(false);
    let draw = reply(&mut page, &recover[1], actual.clone());
    assert_eq!(draw.len(), 1);
    assert_eq!(
        draw[0]["data"]["notice"],
        "Couldn't save the changes. Showing the last confirmed layout."
    );
    assert_eq!(draw[0]["data"]["rows"][0]["id"], "a");
    assert_eq!(draw[0]["data"]["rows"][1]["shown"], true);
    let retry = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    assert_eq!(retry[0]["data"]["notice"], "Saving changes…");
    assert_eq!(retry[1]["layout"], actual);
    assert_eq!(retry[1]["edit"], json!({"hidden":{"a":true}}));
    let reread = fail(&mut page, &retry[1]);
    assert_eq!(fail(&mut page, &reread[1]), draw);
}

#[test]
fn conflict_uses_server_rows_and_stops_the_queue() {
    let mut page = ready();
    let save = send(&mut page, json!({"op":"arrangeMove","arg":"a","by":1}));
    assert_eq!(save[1]["edit"], json!({"order":["b","a"],"hidden":{}}));
    send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    let result =
        json!({"outcome":"changed-elsewhere","rows":[{"id":"new","title":"New","hidden":false}]});
    let effects = reply(&mut page, &save[1], result);
    assert_eq!(effects.len(), 1);
    assert_eq!(
        effects[0]["data"]["notice"],
        "The layout changed on another device. Review the sections and try again."
    );
    assert_eq!(
        effects[0]["data"]["rows"],
        json!([{"id":"new","title":"New","shown":true,"detail":"Shown when it has something in it"}])
    );
}

#[test]
fn crossed_loads_and_retry_only_draw_the_current_page() {
    let mut page = Arrange::default();
    let show = send(&mut page, json!({"op":"show"}));
    reply(&mut page, &show[1], json!([{"id":7,"name":"Movies"}]));
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    assert!(reply(&mut page, &show[2], Value::Null).is_empty());
    let failed = fail(&mut page, &library[1]);
    assert_eq!(
        failed[0]["data"]["message"],
        "Can't load these sections. Check the connection to Silo and try again."
    );
    let retry = send(&mut page, json!({"op":"arrangePage","arg":1}));
    assert_eq!(retry[1]["library"], 7);
    assert_eq!(
        reply(&mut page, &retry[1], layout())[0]["data"]["title"],
        "Movies"
    );
    let home = send(&mut page, json!({"op":"arrangePage","arg":0}));
    let local = reply(&mut page, &home[1], Value::Null);
    send(&mut page, json!({"op":"leave"}));
    assert!(reply(&mut page, &local[0], rails()).is_empty());
}

#[test]
fn same_viewer_saves_finish_after_navigation_without_redrawing() {
    let mut page = ready();
    let home = send(&mut page, json!({"op":"arrangeShow","arg":"b"}));
    send(&mut page, json!({"op":"arrangeMove","arg":"a","by":1}));
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    reply(&mut page, &library[1], layout());
    let save = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    send(&mut page, json!({"op":"leave"}));
    let read = fail(&mut page, &save[1]);
    assert_eq!(read[0]["library"], 7);
    let result = json!({"outcome":"saved","rows":layout()["rows"]});
    let next = reply(&mut page, &home[1], result.clone());
    assert_eq!(next.len(), 1);
    assert_eq!(next[0]["op"], "save");
    assert!(next[0].get("library").is_none());
    assert_eq!(next[0]["edit"], json!({"order":["b","a"],"hidden":{}}));
    assert!(reply(&mut page, &next[0], result).is_empty());
    assert_eq!(
        fail(&mut page, &read[0]),
        vec![
            json!({"op":"notice","words":"Couldn't save the changes. Showing the last confirmed layout."})
        ]
    );
}

#[test]
fn forget_invalidates_every_request_including_queued_writes() {
    let mut page = ready();
    let save = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    send(&mut page, json!({"op":"arrangeShow","arg":"b"}));
    let old = send(&mut page, json!({"op":"show"}));
    reply(&mut page, &old[1], json!([{"id":7,"name":"Movies"}]));
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    send(&mut page, json!({"op":"arrangePage","arg":0}));
    send(&mut page, json!({"op":"forget"}));
    let fresh = send(&mut page, json!({"op":"show"}));
    assert_eq!(fresh[0]["data"]["pages"], json!([]));
    assert!(fresh[1]["ticket"].as_u64().unwrap() > library[1]["ticket"].as_u64().unwrap());
    assert!(reply(&mut page, &old[1], json!([{"id":7,"name":"Old"}])).is_empty());
    assert!(reply(&mut page, &library[1], layout()).is_empty());
    assert!(reply(
        &mut page,
        &save[1],
        json!({"outcome":"saved","rows":layout()["rows"]})
    )
    .is_empty());
    let draw = reply(&mut page, &fresh[2], json!({"scoped":false,"rows":[]}));
    assert_eq!(draw[0]["data"]["pages"], json!([]));
    assert_eq!(draw[0]["data"]["rows"], json!([]));
}

#[test]
fn reopening_home_reads_only_after_both_edits_land() {
    let mut page = ready();
    let first = send(&mut page, json!({"op":"arrangeShow","arg":"b"}));
    send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    send(&mut page, json!({"op":"leave"}));
    let reopen = send(&mut page, json!({"op":"show"}));
    assert_eq!(reopen.len(), 2);
    assert_eq!(reopen[0]["data"]["message"], "Loading Home sections...");
    assert_eq!(reopen[1]["op"], "libraries");
    let mut saved = layout();
    saved["rows"][1]["hidden"] = json!(false);
    let second = reply(
        &mut page,
        &first[1],
        json!({"outcome":"saved","rows":saved["rows"]}),
    );
    assert_eq!(second.len(), 1);
    assert_eq!(second[0]["op"], "save");
    assert_eq!(second[0]["layout"], saved);
    assert_eq!(second[0]["edit"], json!({"hidden":{"a":true}}));
    saved["rows"][0]["hidden"] = json!(true);
    let load = reply(
        &mut page,
        &second[0],
        json!({"outcome":"saved","rows":saved["rows"]}),
    );
    assert_eq!(load, vec![json!({"op":"layout","ticket":6})]);
    let draw = reply(&mut page, &load[0], saved);
    assert_eq!(draw[0]["data"]["rows"][0]["shown"], false);
    assert_eq!(draw[0]["data"]["rows"][1]["shown"], true);
}

#[test]
fn leaving_a_waiting_page_drops_its_reload_and_preserves_the_new_page() {
    let mut page = ready();
    let save = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    let reopen = send(&mut page, json!({"op":"show"}));
    assert_eq!(reopen.len(), 2);
    reply(&mut page, &reopen[1], json!([{"id":7,"name":"Movies"}]));
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    assert_eq!(library[1]["library"], 7);
    reply(&mut page, &library[1], layout());
    assert!(reply(
        &mut page,
        &save[1],
        json!({"outcome":"saved","rows":[]})
    )
    .is_empty());
    let edit = send(&mut page, json!({"op":"arrangeShow","arg":"b"}));
    assert_eq!(edit[1]["library"], 7);
    assert_eq!(edit[1]["layout"], layout());
}

#[test]
fn library_reopens_after_recovery_even_while_home_is_saving() {
    let mut page = ready();
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    reply(&mut page, &library[1], layout());
    let save = send(&mut page, json!({"op":"arrangeShow","arg":"b"}));
    send(&mut page, json!({"op":"arrangeMove","arg":"a","by":1}));
    let home = send(&mut page, json!({"op":"arrangePage","arg":0}));
    reply(&mut page, &home[1], layout());
    let other = send(&mut page, json!({"op":"arrangeShow","arg":"a"}));
    let reopen = send(&mut page, json!({"op":"arrangePage","arg":1}));
    assert_eq!(reopen.len(), 1);
    assert_eq!(reopen[0]["data"]["title"], "Movies");
    let recovery = fail(&mut page, &save[1]);
    assert_eq!(recovery, vec![json!({"op":"layout","library":7,"ticket":7})]);
    let effects = reply(&mut page, &recovery[0], layout());
    assert_eq!(effects.len(), 2);
    assert_eq!(effects[0]["op"], "notice");
    assert_eq!(effects[1], json!({"op":"layout","library":7,"ticket":8}));
    let draw = reply(&mut page, &effects[1], json!({"scoped":true,"rows":[]}));
    assert_eq!(draw[0]["data"]["rows"], json!([]));
    assert!(reply(
        &mut page,
        &other[1],
        json!({"outcome":"saved","rows":[]})
    )
    .is_empty());
}

#[test]
fn library_cannot_fall_back_to_home_or_retarget_a_stale_selection() {
    let mut page = ready();
    let library = send(&mut page, json!({"op":"arrangePage","arg":1}));
    for arg in [json!(2), json!(-1), Value::Null] {
        assert!(send(&mut page, json!({"op":"arrangePage","arg":arg})).is_empty());
    }
    let failed = reply(&mut page, &library[1], Value::Null);
    assert_eq!(failed[0]["data"]["message"], super::READ);
    assert_eq!(failed[0]["data"]["title"], "Movies");
    assert!(send(&mut page, json!({"op":"arrangeShow","arg":"a"})).is_empty());
    let retry = send(&mut page, json!({"op":"arrangePage","arg":1}));
    assert_eq!(retry[1]["library"], 7);
}

#[test]
fn returning_waits_for_a_fresh_menu_and_home_can_retry_without_libraries() {
    let mut page = ready();
    send(&mut page, json!({"op":"leave"}));
    let show = send(&mut page, json!({"op":"show"}));
    assert_eq!(show[0]["data"]["pages"], json!([]));
    assert!(send(&mut page, json!({"op":"arrangePage","arg":1})).is_empty());
    fail(&mut page, &show[1]);
    let failed = fail(&mut page, &show[2]);
    assert_eq!(failed[0]["data"]["pages"], json!([{"name":"Home","on":true}]));
    let retry = send(&mut page, json!({"op":"arrangePage","arg":0}));
    assert_eq!(retry[1]["op"], "layout");
    assert_eq!(reply(&mut page, &retry[1], layout())[0]["data"]["rows"][0]["id"], "a");
}

#[test]
fn local_order_and_visibility_survive_store_restart_for_only_the_right_profile_and_server() {
    use crate::{runtime::catalog::layout, store::Store};
    let dir = std::env::temp_dir().join(format!("luge-arrange-{}", std::process::id()));
    std::fs::create_dir(&dir).unwrap();
    let path = dir.join("prefs.json");
    let who = json!({"serverUrl":"https://one.test","userId":"reader","profileId":"first"});
    let mut store = Store::open(vec![path.clone()]);
    let mut page = Arrange::default();
    let show = send(&mut page, json!({"op":"show"}));
    let read = reply(&mut page, &show[2], Value::Null);
    reply(&mut page, &read[0], rails());
    assert!(send(&mut page, json!({"op":"arrangeShow","arg":"missing"})).is_empty());
    for op in ["arrangeMove", "arrangeShow"] {
        let effects = send(&mut page, json!({"op":op,"arg":"b","by":-1,
            "local":layout::read_local(&store, &who)}));
        assert_eq!(effects[0]["op"], "local");
        layout::write_local(&mut store, &who, &effects[0]["value"]);
    }
    store.save();
    drop(store);
    let reopened = Store::open(vec![path.clone()]);
    std::fs::remove_file(path).unwrap();
    std::fs::remove_dir(dir).unwrap();
    let saved = layout::read_local(&reopened, &who);
    assert_eq!(saved, json!({"order":["b","a"],"hidden":["b"]}));
    for other in [json!({"serverUrl":"https://one.test","userId":"reader","profileId":"second"}),
                  json!({"serverUrl":"https://one.test","userId":"other","profileId":"first"}),
                  json!({"serverUrl":"https://two.test","userId":"reader","profileId":"first"})] {
        assert_eq!(layout::read_local(&reopened, &other), json!({"order":[],"hidden":[]}));
    }
    let mut fresh = Arrange::default();
    let show = send(&mut fresh, json!({"op":"show"}));
    let read = reply(&mut fresh, &show[2], Value::Null);
    let draw = send(&mut fresh, json!({"op":"reply","ticket":read[0]["ticket"],"result":rails(),"local":saved}));
    assert_eq!(draw[0]["data"]["rows"][0]["id"], "b");
    assert_eq!(draw[0]["data"]["rows"][0]["shown"], false);
    let visible = layout::arrange_home_rails(rails().as_array().unwrap(), &saved, false);
    assert_eq!(visible.len(), 1);
    assert_eq!(visible[0]["id"], "a");
}

#[test]
fn moving_to_an_end_preserves_the_order_of_the_other_rows() {
    let mut page = Arrange::default();
    let show = send(&mut page, json!({"op":"show"}));
    let rows = json!({"rows":[{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"}]});
    reply(&mut page, &show[2], rows);
    let moved = send(&mut page, json!({"op":"arrangeMove","arg":"a","by":3}));
    assert_eq!(moved[1]["edit"]["order"], json!(["b","c","d","a"]));
}

#[test]
fn end_moves_and_zero_move_preserve_order() {
    for (id, by, expected) in [("c", -2, json!(["c","a","b","d"])), ("b", 2, json!(["a","c","d","b"])), ("b", 1, json!(["a","c","b","d"]))] {
        let mut page = Arrange::default();
        let show = send(&mut page, json!({"op":"show"}));
        reply(&mut page, &show[2], json!({"rows":[{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"}]}));
        assert!(send(&mut page, json!({"op":"arrangeMove","arg":id,"by":0})).is_empty());
        let moved = send(&mut page, json!({"op":"arrangeMove","arg":id,"by":by}));
        assert_eq!(moved[1]["edit"]["order"], expected);
        let recover = fail(&mut page, &moved[1]);
        let recovered = reply(&mut page, &recover[1], json!({"rows":[{"id":"a"},{"id":"b"},{"id":"c"},{"id":"d"}]}));
        assert_eq!(recovered[0]["data"]["rows"].as_array().unwrap().iter().map(|r| r["id"].as_str().unwrap()).collect::<Vec<_>>(), ["a","b","c","d"]);
    }
}
