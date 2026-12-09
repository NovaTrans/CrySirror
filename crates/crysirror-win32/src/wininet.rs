// SPDX-License-Identifier: Apache-2.0
//! Synchronous ANSI WinINet over a client-authorized HTTP transport. The object
//! kinds, parent checks and failure-to-last-error convention adapt MWEMU's
//! api/windows/libraries/http.rs. URL reads and header queries are new here.
use crysirror_core::service::{HttpMethod, HttpRequest, HttpResponse};
use std::collections::BTreeMap;

pub const INVALID_HANDLE: u32 = 6;
pub const NOT_SUPPORTED: u32 = 50;
pub const INVALID_PARAMETER: u32 = 87;
pub const INSUFFICIENT_BUFFER: u32 = 122;
pub const WRONG_HANDLE_TYPE: u32 = 12018;
pub const HEADER_NOT_FOUND: u32 = 12150;
const LIMIT: u32 = 8 << 20;
const MEMORY_LIMIT: usize = 32 << 20;

/// HTTP connection state reserved by InternetConnect, before any network I/O.
pub struct Connection {
    pub server: String,
    pub port: u16,
    pub flags: u32,
    pub context: u32,
}

enum Object {
    Session {
        agent: String,
    },
    Connection(Connection),
    Request {
        response: HttpResponse,
        offset: usize,
        charge: usize,
    },
}

#[derive(Default)]
pub struct Internet {
    objects: BTreeMap<u32, (u32, Object)>,
    next: u32,
    resident: usize,
    last_error: u32,
}

impl Internet {
    pub fn set_last_error(&mut self, value: u32) {
        self.last_error = value;
    }

    pub fn last_error(&self) -> u32 {
        self.last_error
    }

    pub fn result(&mut self, value: Result<u32, u32>) -> u32 {
        value.unwrap_or_else(|error| {
            self.last_error = error;
            0
        })
    }

    fn insert(&mut self, parent: u32, object: Object) -> Result<u32, u32> {
        if self.objects.len() >= 1024 {
            return Err(8);
        }
        self.next = self.next.checked_add(1).ok_or(8u32)?;
        self.objects.insert(self.next, (parent, object));
        Ok(self.next)
    }

    fn session(&self, id: u32) -> Result<&str, u32> {
        match self.objects.get(&id) {
            Some((_, Object::Session { agent })) => Ok(agent),
            Some(_) => Err(WRONG_HANDLE_TYPE),
            None => Err(INVALID_HANDLE),
        }
    }

    pub fn open(
        &mut self,
        agent: &str,
        access: u32,
        proxy: &str,
        bypass: &str,
        flags: u32,
    ) -> Result<u32, u32> {
        if !matches!(access, 0 | 1) || !proxy.is_empty() || !bypass.is_empty() || flags != 0 {
            return Err(NOT_SUPPORTED);
        }
        if agent.len() > 4096 {
            return Err(INVALID_PARAMETER);
        }
        self.insert(
            0,
            Object::Session {
                agent: agent.to_owned(),
            },
        )
    }

    pub fn connect(
        &mut self,
        parent: u32,
        server: &str,
        port: u16,
        service: u32,
        flags: u32,
        context: u32,
    ) -> Result<u32, u32> {
        self.session(parent)?;
        if service != 3 {
            return Err(NOT_SUPPORTED);
        }
        if server.is_empty() || server.len() > 8192 {
            return Err(INVALID_PARAMETER);
        }
        // HTTP InternetConnect reserves a handle; connection establishment
        // occurs when a request is sent. Only OpenUrl(session, ...) is provided.
        self.insert(
            parent,
            Object::Connection(Connection {
                server: server.to_owned(),
                port,
                flags,
                context,
            }),
        )
    }

    pub fn connection(&self, id: u32) -> Result<&Connection, u32> {
        match self.objects.get(&id) {
            Some((_, Object::Connection(c))) => Ok(c),
            Some(_) => Err(WRONG_HANDLE_TYPE),
            None => Err(INVALID_HANDLE),
        }
    }

    pub fn prepare_url(
        &self,
        parent: u32,
        url: String,
        headers: &str,
        flags: u32,
    ) -> Result<HttpRequest, u32> {
        let agent = self.session(parent)?;
        // EXISTING_CONNECT, RELOAD, NO_CACHE_WRITE. The host has no response cache.
        if flags & !(0x2000_0000 | 0x8000_0000 | 0x0400_0000) != 0 {
            return Err(NOT_SUPPORTED);
        }
        if url.len() > 8192 || headers.len() > 8192 {
            return Err(INVALID_PARAMETER);
        }
        let mut fields = Vec::new();
        for line in headers.lines().filter(|line| !line.is_empty()) {
            let (k, v) = line.split_once(':').ok_or(INVALID_PARAMETER)?;
            fields.push((k.to_owned(), v.trim().to_owned()));
        }
        if !agent.is_empty()
            && !fields
                .iter()
                .any(|(k, _)| k.eq_ignore_ascii_case("User-Agent"))
        {
            fields.push(("User-Agent".into(), agent.to_owned()));
        }
        Ok(HttpRequest {
            url,
            method: HttpMethod::Get,
            headers: fields,
            body: Vec::new(),
            response_limit: LIMIT,
            timeout_ms: 10000,
        })
    }

    pub fn attach(&mut self, parent: u32, response: HttpResponse) -> Result<u32, u32> {
        self.session(parent)?;
        let charge = response
            .headers
            .iter()
            .fold(response.body.len(), |n, (k, v)| {
                n.saturating_add(k.len()).saturating_add(v.len())
            });
        if response.body.len() > LIMIT as usize || charge > MEMORY_LIMIT - self.resident {
            return Err(8);
        }
        let handle = self.insert(
            parent,
            Object::Request {
                response,
                offset: 0,
                charge,
            },
        )?;
        self.resident += charge;
        Ok(handle)
    }

    pub fn read(&mut self, id: u32, count: usize) -> Result<&[u8], u32> {
        self.read_checked(id, count, |_| Ok(()))
    }

    /// Publish bytes and their count before advancing the request. A rejected
    /// guest output leaves the same bytes available to the next valid read.
    pub fn read_checked(
        &mut self,
        id: u32,
        count: usize,
        publish: impl FnOnce(&[u8]) -> Result<(), u32>,
    ) -> Result<&[u8], u32> {
        match self.objects.get_mut(&id) {
            Some((
                _,
                Object::Request {
                    response, offset, ..
                },
            )) => {
                let start = *offset;
                let end = start.saturating_add(count).min(response.body.len());
                let bytes = &response.body[start..end];
                publish(bytes)?;
                *offset = end;
                Ok(bytes)
            }
            Some(_) => Err(WRONG_HANDLE_TYPE),
            None => Err(INVALID_HANDLE),
        }
    }

    /// len includes the terminating byte on ERROR_INSUFFICIENT_BUFFER, and
    /// excludes it after a successful string query. Advance index on success.
    pub fn query(
        &self,
        id: u32,
        level: u32,
        len: &mut u32,
        index: &mut u32,
    ) -> Result<Vec<u8>, u32> {
        let response = match self.objects.get(&id) {
            Some((_, Object::Request { response, .. })) => response,
            Some(_) => return Err(WRONG_HANDLE_TYPE),
            None => return Err(INVALID_HANDLE),
        };
        let numeric = level & 0x2000_0000 != 0;
        let code = level & !0x2000_0000;
        let value = match code {
            19 if *index == 0 => response.status.to_string(),
            19 => return Err(HEADER_NOT_FOUND),
            5 | 1 => {
                let field = if code == 5 {
                    "content-length"
                } else {
                    "content-type"
                };
                response
                    .headers
                    .iter()
                    .filter(|(k, _)| k.eq_ignore_ascii_case(field))
                    .nth(*index as usize)
                    .map(|(_, v)| v.clone())
                    .ok_or(HEADER_NOT_FOUND)?
            }
            _ => return Err(NOT_SUPPORTED),
        };
        let mut bytes = if numeric {
            value
                .parse::<u32>()
                .map_err(|_| INVALID_PARAMETER)?
                .to_le_bytes()
                .to_vec()
        } else {
            value.into_bytes()
        };
        let used = bytes.len() as u32;
        if !numeric {
            bytes.push(0)
        }
        if (*len as usize) < bytes.len() {
            *len = bytes.len() as u32;
            return Err(INSUFFICIENT_BUFFER);
        }
        *len = used;
        *index += 1;
        Ok(bytes)
    }

    pub fn close(&mut self, id: u32) -> Result<u32, u32> {
        if !self.objects.contains_key(&id) {
            return Err(INVALID_HANDLE);
        }
        // Supported handles form a two-level tree rooted at a session.
        self.objects.retain(|&key, (parent, obj)| {
            let keep = key != id && *parent != id;
            if !keep && let Object::Request { charge, .. } = obj {
                self.resident -= *charge
            }
            keep
        });
        Ok(1)
    }
}
