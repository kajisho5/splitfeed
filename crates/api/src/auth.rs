//! 管理画面の認証。
//!
//! 1. アプリが一回限りのコードを作る（[`Auth::issue_bootstrap`]）。60秒で失効し、1回使うと失効する
//! 2. ブラウザがそのコードを送ると、合い鍵（クッキーに入れる）と CSRF 用の合言葉を発行する
//! 3. まちがったコードが続いたら、しばらく受け付けない
//!
//! コード・合い鍵・合言葉は、ログにも URL にも診断にも出さない。

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant};

use splitfeed_core::Secret;
use subtle::ConstantTimeEq;

/// 一回限りのコードが使える時間。
pub const BOOTSTRAP_TTL: Duration = Duration::from_secs(60);
/// 合い鍵が使える時間。使うたびに延びる。
pub const SESSION_TTL: Duration = Duration::from_secs(12 * 60 * 60);
/// 同時に持てる合い鍵の数。超えたら、いちばん古いものを捨てる。
const MAX_SESSIONS: usize = 8;
/// これだけ続けてまちがえたら、しばらく受け付けない。
const MAX_FAILURES: u32 = 5;
const LOCKOUT: Duration = Duration::from_secs(60);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AuthError {
    /// コードが違う、失効した、もう使われた。
    Invalid,
    /// まちがいが続いたので、いまは受け付けない。
    Locked { retry_after: Duration },
}

/// 発行した合い鍵と合言葉。
#[derive(Debug)]
pub struct NewSession {
    pub token: Secret,
    pub csrf: Secret,
}

struct Bootstrap {
    code: Secret,
    expires: Instant,
}

struct Session {
    csrf: Secret,
    expires: Instant,
    created: Instant,
}

#[derive(Default)]
struct Inner {
    bootstrap: Option<Bootstrap>,
    sessions: HashMap<String, Session>,
    failures: u32,
    locked_until: Option<Instant>,
}

#[derive(Default)]
pub struct Auth {
    inner: Mutex<Inner>,
}

/// 256ビットの乱数を16進で書いたもの。
fn random_token() -> Secret {
    let mut raw = [0u8; 32];
    rand::fill(&mut raw[..]);
    let mut text = String::with_capacity(64);
    for byte in raw {
        text.push(char::from_digit(u32::from(byte >> 4), 16).expect("hex digit"));
        text.push(char::from_digit(u32::from(byte & 15), 16).expect("hex digit"));
    }
    Secret::new(text)
}

impl Auth {
    fn lock(&self) -> std::sync::MutexGuard<'_, Inner> {
        self.inner.lock().expect("auth lock")
    }

    /// 一回限りのコードを作る。前に作ったコードは使えなくなる。
    pub fn issue_bootstrap(&self) -> Secret {
        self.issue_bootstrap_at(Instant::now())
    }

    pub fn issue_bootstrap_at(&self, now: Instant) -> Secret {
        let code = random_token();
        self.lock().bootstrap = Some(Bootstrap {
            code: code.clone(),
            expires: now + BOOTSTRAP_TTL,
        });
        code
    }

    /// コードを合い鍵に取り替える。
    pub fn redeem(&self, code: &str) -> Result<NewSession, AuthError> {
        self.redeem_at(code, Instant::now())
    }

    pub fn redeem_at(&self, code: &str, now: Instant) -> Result<NewSession, AuthError> {
        let mut inner = self.lock();
        if let Some(until) = inner.locked_until {
            if now < until {
                return Err(AuthError::Locked {
                    retry_after: until - now,
                });
            }
            inner.locked_until = None;
            inner.failures = 0;
        }
        let valid = inner
            .bootstrap
            .as_ref()
            .is_some_and(|bootstrap| now < bootstrap.expires && bootstrap.code.matches(code));
        if !valid {
            inner.failures += 1;
            if inner.failures >= MAX_FAILURES {
                inner.locked_until = Some(now + LOCKOUT);
                // 当てずっぽうが続いたら、出してあるコードも捨てる。
                inner.bootstrap = None;
            }
            return Err(AuthError::Invalid);
        }
        inner.bootstrap = None;
        inner.failures = 0;

        inner.sessions.retain(|_, session| now < session.expires);
        while inner.sessions.len() >= MAX_SESSIONS {
            let oldest = inner
                .sessions
                .iter()
                .min_by_key(|(_, session)| session.created)
                .map(|(token, _)| token.clone())
                .expect("there is a session to drop");
            inner.sessions.remove(&oldest);
        }
        let token = random_token();
        let csrf = random_token();
        inner.sessions.insert(
            token.expose().to_owned(),
            Session {
                csrf: csrf.clone(),
                expires: now + SESSION_TTL,
                created: now,
            },
        );
        Ok(NewSession { token, csrf })
    }

    /// 合い鍵が有効なら、その CSRF 用の合言葉を返す。有効期限を延ばす。
    pub fn session(&self, token: &str) -> Option<Secret> {
        self.session_at(token, Instant::now())
    }

    pub fn session_at(&self, token: &str, now: Instant) -> Option<Secret> {
        let mut inner = self.lock();
        // 合い鍵は256ビットの乱数なので、表を引く時間から中身を当てることはできない。
        let session = inner.sessions.get_mut(token)?;
        if now >= session.expires {
            inner.sessions.remove(token);
            return None;
        }
        session.expires = now + SESSION_TTL;
        Some(session.csrf.clone())
    }

    /// 合い鍵と合言葉の組が正しいか。
    pub fn csrf_ok(&self, token: &str, presented: &str) -> bool {
        self.session(token)
            .is_some_and(|csrf| bool::from(csrf.expose().as_bytes().ct_eq(presented.as_bytes())))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_code_works_once() {
        let auth = Auth::default();
        let code = auth.issue_bootstrap();
        assert_eq!(code.expose().len(), 64);
        let session = auth.redeem(code.expose()).expect("accepted");
        assert!(auth.redeem(code.expose()).is_err(), "used codes are dead");
        let csrf = auth.session(session.token.expose()).expect("valid session");
        assert_eq!(csrf, session.csrf);
        assert!(auth.csrf_ok(session.token.expose(), session.csrf.expose()));
        assert!(!auth.csrf_ok(session.token.expose(), "wrong"));
        assert!(!auth.csrf_ok("wrong", session.csrf.expose()));
        assert!(auth.session("unknown").is_none());
    }

    #[test]
    fn a_code_expires_and_a_new_code_kills_the_old_one() {
        let auth = Auth::default();
        let start = Instant::now();
        let code = auth.issue_bootstrap_at(start);
        assert!(matches!(
            auth.redeem_at(code.expose(), start + BOOTSTRAP_TTL),
            Err(AuthError::Invalid)
        ));

        let first = auth.issue_bootstrap_at(start);
        let second = auth.issue_bootstrap_at(start);
        assert!(auth.redeem_at(first.expose(), start).is_err());
        assert!(auth.redeem_at(second.expose(), start).is_ok());
    }

    #[test]
    fn wrong_codes_lock_the_door_for_a_while() {
        let auth = Auth::default();
        let start = Instant::now();
        let code = auth.issue_bootstrap_at(start);
        for _ in 0..MAX_FAILURES {
            assert!(matches!(
                auth.redeem_at("nope", start),
                Err(AuthError::Invalid)
            ));
        }
        // 正しいコードでも、閉じているあいだは通らない。しかも捨てられている。
        assert!(matches!(
            auth.redeem_at(code.expose(), start),
            Err(AuthError::Locked { .. })
        ));
        let later = start + LOCKOUT;
        assert!(matches!(
            auth.redeem_at(code.expose(), later),
            Err(AuthError::Invalid)
        ));
        let fresh = auth.issue_bootstrap_at(later);
        assert!(auth.redeem_at(fresh.expose(), later).is_ok());
    }

    #[test]
    fn sessions_expire_and_the_oldest_is_dropped_when_full() {
        let auth = Auth::default();
        let start = Instant::now();
        let mut tokens = Vec::new();
        for index in 0..=MAX_SESSIONS {
            let now = start + Duration::from_secs(index as u64);
            let code = auth.issue_bootstrap_at(now);
            tokens.push(auth.redeem_at(code.expose(), now).unwrap().token);
        }
        let now = start + Duration::from_secs(60);
        assert!(
            auth.session_at(tokens[0].expose(), now).is_none(),
            "oldest dropped"
        );
        assert!(auth.session_at(tokens[1].expose(), now).is_some());
        let expired = now + SESSION_TTL;
        assert!(auth.session_at(tokens[1].expose(), expired).is_none());
    }
}
