//! One handle per active session. Clones share image capability discovery.
//! The client owns viewer checks, authentication, retries and transport.
pub(crate) mod browse;
mod collection_sharing;
pub(crate) use collection_sharing::Sharing;
pub(crate) mod cards;
pub(crate) mod discovery;
#[cfg(test)]
mod tests;

use crate::runtime::{
    client::{Client, Error, Result, Session},
    tasks::{Shared, Spawner},
};
use serde_json::Value;
use std::{
    cell::RefCell,
    fmt::Write,
    future::{poll_fn, Future},
    pin::pin,
    rc::Rc,
    task::Poll,
};

#[derive(Clone)]
pub(crate) struct Library {
    client: Client,
    who: Session,
    spawner: Spawner,
    capabilities: Rc<RefCell<Option<Shared<Result<Value>>>>>,
    // Join the active viewer's existing library read, never an account-wide list.
    viewer_libraries: Rc<RefCell<Option<Shared<Result<Value>>>>>,
}

impl Library {
    pub(crate) fn new(client: Client, who: Session, spawner: Spawner) -> Self {
        Self { client, who, spawner, capabilities: Default::default(), viewer_libraries: Default::default() }
    }

    pub(crate) fn bind_libraries(&self, read: Shared<Result<Value>>) {
        *self.viewer_libraries.borrow_mut() = Some(read);
    }

    pub(crate) fn viewer_libraries(&self) -> Option<Shared<Result<Value>>> {
        self.viewer_libraries.borrow().clone()
    }

    async fn get(&self, path: impl Into<String>) -> Result<Value> {
        self.client.get(&self.who, path).await
    }
}

fn array(value: &Value) -> Result<&[Value]> {
    value.as_array().map(Vec::as_slice).ok_or_else(Error::invalid)
}

fn list(value: &Value) -> &[Value] {
    value.as_array().map(Vec::as_slice).unwrap_or_default()
}

fn nonempty(value: &Value) -> Option<&str> {
    value.as_str().filter(|s| !s.is_empty())
}

fn key(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Number(n) if n.is_f64() => n.as_f64().unwrap().to_string(),
        Value::Number(n) => n.to_string(),
        _ => String::new(),
    }
}

// Directly mapped fields preserve explicit null while omitting absent keys.
fn project(row: &Value, fields: &[(&str, &str)]) -> Value {
    Value::Object(fields.iter().filter_map(|&(from, to)| {
        Some((to.to_owned(), row.get(from)?.clone()))
    }).collect())
}

// A path segment uses encodeURIComponent, while form parameters use + for
// spaces and also escape ! ' ( ) ~. Never run signed artwork through either.
fn encode(raw: &str, form: bool) -> String {
    let mut out = String::new();
    for byte in raw.bytes() {
        if byte.is_ascii_alphanumeric() || b"-_.*".contains(&byte) || (!form && b"!'()~".contains(&byte)) {
            out.push(char::from(byte));
        } else if byte == b' ' && form {
            out.push('+');
        } else {
            write!(out, "%{byte:02X}").unwrap();
        }
    }
    out
}

pub(crate) fn segment(raw: &str) -> String { encode(raw, false) }

#[derive(Clone, Default)]
pub(crate) struct Params(Vec<(String, String)>);

impl Params {
    pub(crate) fn add(&mut self, field: &str, value: impl ToString) {
        self.0.push((field.to_owned(), value.to_string()));
    }

    fn optional(&mut self, field: &str, value: Option<&str>) {
        if let Some(value) = value { self.add(field, value); }
    }

    fn append(&mut self, tail: &Self) {
        self.0.extend_from_slice(&tail.0);
    }

    fn has(&self, field: &str) -> bool {
        self.0.iter().any(|(key, _)| key == field)
    }

    pub(crate) fn path(&self, base: &str) -> String {
        let mut path = base.to_owned();
        for (index, (field, value)) in self.0.iter().enumerate() {
            path.push(if index == 0 { '?' } else { '&' });
            path.push_str(&encode(field, true));
            path.push('=');
            path.push_str(&encode(value, true));
        }
        path
    }
}

// Poll independent reads together on the core thread. Dropping the parent
// drops its outstanding reads. Completions stay in the original layout order.
async fn together<A, B>(
    a: impl Future<Output = Result<A>>, b: impl Future<Output = Result<B>>,
) -> Result<(A, B)> {
    let (mut a, mut b) = (pin!(a), pin!(b));
    let (mut left, mut right) = (None, None);
    poll_fn(|cx| {
        if left.is_none() {
            if let Poll::Ready(value) = a.as_mut().poll(cx) { left = Some(value?); }
        }
        if right.is_none() {
            if let Poll::Ready(value) = b.as_mut().poll(cx) { right = Some(value?); }
        }
        if left.is_some() && right.is_some() {
            Poll::Ready(Ok((left.take().unwrap(), right.take().unwrap())))
        } else {
            Poll::Pending
        }
    }).await
}

async fn ordered<T, F: Future<Output = Result<T>>>(work: impl Iterator<Item = F>) -> Result<Vec<T>> {
    let mut jobs: Vec<_> = work.map(|job| (Box::pin(job), None)).collect();
    poll_fn(|cx| {
        let mut pending = false;
        for (job, result) in &mut jobs {
            if result.is_some() { continue }
            match job.as_mut().poll(cx) {
                Poll::Ready(Ok(value)) => *result = Some(value),
                Poll::Ready(Err(error)) => return Poll::Ready(Err(error)),
                Poll::Pending => pending = true,
            }
        }
        if pending { Poll::Pending } else { Poll::Ready(Ok(())) }
    }).await?;
    Ok(jobs.into_iter().map(|(_, result)| result.unwrap()).collect())
}
