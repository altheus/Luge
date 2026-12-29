use super::*;

fn respond(f: &mut Fixture, verb: &str, path: &str, status: u16, data: Value) {
    f.tasks.drain();
    let (id,Work::Fetch { method,url,heads,body,.. }) = f.fetch() else { unreachable!() };
    assert_eq!(method,verb);
    if verb == "PUT" {
        let written: Value = serde_json::from_str(&body).expect("Add requires a JSON body");
        assert_eq!(written, json!({"position":0}));
    } else { assert!(body.is_empty()); }
    assert_eq!(url,format!("{HOME}/api/v2{path}"));
    assert!(heads.lines().any(|h| h == "x-profile-id: one"));
    assert!(heads.lines().any(|h| h == "x-profile-token: profile-one"));
    f.answer(id,status,data);
}

fn choices(f: &mut Fixture, title: &str, contains: bool) {
    respond(f,"GET","/collections/capabilities",200,json!({"allowed":true,"contains_item":true,"items_batch":true}));
    respond(f,"GET",&format!("/collections?contains_item={title}"),200,json!({"items":[
        {"id":"a/b","name":"Rain","creator_profile_id":"one","collection_type":"manual","contains":contains}
    ]}));
}

#[test]
fn collections_movie_and_series_confirm_then_reread_the_title_not_the_episode() {
    for (id,action) in [("m","more"),("s","seriesMore")] {
        let (mut f,pages) = setup(false);
        if id == "m" {
            let read = film_visit(&mut f,&pages,None);
            reply(&mut f,read,review::watch_at(0));
        } else { review::series(&mut f,&pages,false,false); }
        pages.action(action,&[json!(id)]);
        pick(&pages,"Collections",0);
        let path = format!("/catalog/items/{id}/collections");
        respond(&mut f,"GET",&path,200,json!({"items":[]}));
        choices(&mut f,id,false);
        pick(&pages,"Rain",0);
        pick(&pages,"Cancel",0);
        respond(&mut f,"GET",&path,200,json!({"items":[]}));
        choices(&mut f,id,false);
        for (has,verb,label) in [(false,"PUT","Add"),(true,"DELETE","Remove")] {
            pick(&pages,"Rain",usize::from(has));
            pick(&pages,label,0);
            choices(&mut f,id,has);
            respond(&mut f,verb,&format!("/collections/a%2Fb/items/{id}"),204,Value::Null);
            let rows = if has { json!([]) } else { json!([{"id":"a/b","source":"user","title":"Rain"}]) };
            respond(&mut f,"GET",&path,200,json!({"items":rows}));
            choices(&mut f,id,!has);
        }
        let panel = last_page(&pages,"panel");
        assert!(text(&panel["text"]).contains("isn’t in any"));
        pages.ui.panel_back(pages.ui.current_panel());
        pick(&pages,"Collections",0);
        respond(&mut f,"GET",&path,503,Value::Null);
        pick(&pages,"Retry",0);
        respond(&mut f,"GET",&path,200,json!({"items":[]}));
        choices(&mut f,id,false);
        pick(&pages,"Rain",0);
        pick(&pages,"Add",0);
        respond(&mut f,"GET","/collections/capabilities",200,json!({"allowed":false}));
        respond(&mut f,"GET",&path,200,json!({"items":[]}));
        respond(&mut f,"GET","/collections/capabilities",200,json!({"allowed":false}));
        assert_eq!(last_page(&pages,"panel")["lines"].as_array().unwrap().len(),1);
    }
}

#[test]
fn collection_panel_navigation_from_details_pushes_the_selected_source() {
    for (occurrence, route) in [
        (0, "collection:library_collection:1:7:Weekend"),
        (1, "collection:user_collection::7:Weekend"),
    ] {
        let (mut f, pages) = setup(false);
        let read = film_visit(&mut f, &pages, None);
        reply(&mut f, read, review::watch_at(0));
        pages.action("more", &[json!("m")]);
        pick(&pages, "Collections", 0);
        respond(&mut f, "GET", "/catalog/items/m/collections", 200, json!({"items":[
            {"id":"7","source":"library","library_id":"1","title":"Weekend"},
            {"id":"7","source":"user","title":"Weekend"}
        ]}));
        choices(&mut f, "m", false);
        pick(&pages, "Weekend", occurrence);
        let ui = &pages.ui;
        // A direct Effect::Show can fetch the grid but leaves App::asked unset.
        assert!(matches!(ui.take(), Some(Effect::Page(k, _, Value::Null)) if k == "panel"));
        let Some(Effect::Page(kind, id, body)) = ui.take() else {
            panic!("expected a renderer navigation request after closing Collections")
        };
        assert_eq!(kind, "go");
        assert!(matches!(crate::view::Message::read(&kind, id, &body.to_string()).unwrap(),
            crate::view::Message::Go((page, target)) if page == "grid" && target == route));
        assert!(ui.take().is_none(), "must not also start a direct load");
    }
}
