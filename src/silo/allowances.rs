//! Fixed v2 routes only. The manager identifies the actor, never the target.
use super::{encoded, segment, Access, Client, Failure, Profile, Request, Result};
use serde::Deserialize;
use serde_json::Value;

#[derive(Deserialize)]
#[serde(tag="op",rename_all="camelCase")]
pub(super) enum Operation {
    ProfileAllowance { access:String, manager:Profile, target:String, request:Query },
}

#[derive(Deserialize)]
#[serde(tag="action",rename_all="camelCase")]
pub(super) enum Query {
    Capability,
    List { kind:Kind, cursor:Option<String> },
    Search { kind:Kind, term:String, cursor:Option<String> },
    Library { id:String },
    Standing { item:String },
    Change { kind:Kind, item:String, add:bool },
}

#[derive(Deserialize,Clone,Copy)]
#[serde(rename_all="camelCase")]
pub(super) enum Kind { Titles, Personal, Server }

const PATH:&str="/profiles/:id/allowances";
impl Kind {
    fn suffix(self)-> &'static str {
        match self { Self::Titles=>"allowed-titles",Self::Personal=>"allowed-collections",Self::Server=>"allowed-server-collections" }
    }
}

fn route(target:&str,query:Query)->Result<(String,Request)> {
    let base=format!("/profiles/{}",segment(PATH,target)?);
    let next=|cursor:Option<String>|cursor.map(|s|format!("&cursor={}",encoded(&s))).unwrap_or_default();
    use Query::*;
    let path=match query {
        Capability=>"/capabilities/title-allowances".into(),
        List{kind:Kind::Titles,cursor}=>format!("{base}/allowed-titles?limit=50{}",next(cursor)),
        List{kind,cursor:None}=>format!("{base}/{}",kind.suffix()),
        Library{id}=>format!("/library/{}/collections",segment(PATH,&id)?),
        Standing{item}=>format!("/catalog/items/{}/title-allowances",segment(PATH,&item)?),
        Search{kind:Kind::Titles,term,cursor} if !term.trim().is_empty()=>format!("/catalog?source=query&type=video&q={}&limit=50{}",encoded(&term),next(cursor)),
        Search{kind:Kind::Personal,cursor:None,..}=>"/collections".into(),
        Search{kind:Kind::Server,cursor:None,..}=>"/collections/server".into(),
        Change{kind,item,add}=>return Ok((format!("{base}/{}/{}",kind.suffix(),segment(PATH,&item)?),if add {Request::Put}else{Request::Delete})),
        _=>return Err(Failure::invalid(PATH)),
    };
    Ok((path,Request::Get))
}

impl Client<'_> {
    pub(super) fn profile_allowance(&self,op:Operation)->Result<Value>{
        let Operation::ProfileAllowance{access,manager,target,request}=op;
        if manager.id==target {return Err(Failure::invalid(PATH))}
        let (url,method)=route(&target,request)?;
        self.json(PATH,&url,method,Access::Viewer(&access,&manager))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn separate_namespaces_and_escape_opaque_values(){
        for (kind,suffix) in [(Kind::Titles,"allowed-titles"),(Kind::Personal,"allowed-collections"),(Kind::Server,"allowed-server-collections")]{
            for add in [true,false]{
                let (url,method)=route("a/b",Query::Change{kind,item:"x?y".into(),add}).ok().unwrap();
                assert_eq!(url,format!("/profiles/a%2Fb/{suffix}/x%3Fy"));
                assert!(matches!((method,add),(Request::Put,true)|(Request::Delete,false)));
            }
        }
        let (url,_)=route("t",Query::Search{kind:Kind::Titles,term:"A&B".into(),cursor:Some("+/=".into())}).ok().unwrap();
        assert_eq!(url,"/catalog?source=query&type=video&q=A%26B&limit=50&cursor=%2B%2F%3D");
        assert!(route("..",Query::Capability).is_err());
    }
}
