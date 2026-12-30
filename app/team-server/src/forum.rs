//! No local identity fallback and no cached access grants.
use super::*;
use reqwest::{Client, RequestBuilder, Url};
use std::collections::HashSet;
pub const CALLBACK: &str = "http://127.0.0.1:48736/workbench-team/callback";
const PORTAL: Fault = Fault(503, "forum_unavailable", "暂时无法核实论坛授权，请稍后再试");
pub struct Portal {
    pub origin: String,
    pub client: String,
    secret: String,
    http: Client,
    pub(super) allowed: Option<HashSet<String>>,
    #[cfg(test)]
    test_session: Option<(String, String)>,
}
pub struct Profile {
    pub sub: String,
    pub grant: String,
    pub name: String,
    pub username: String,
}
fn origin(s: &str, test: bool) -> anyhow::Result<String> {
    let url = Url::parse(s).map_err(|_| anyhow::anyhow!("论坛地址无效"))?;
    ensure!(
        url.has_host()
            && url.username().is_empty()
            && url.password().is_none()
            && url.path() == "/"
            && url.query().is_none()
            && url.fragment().is_none(),
        "请使用论坛根地址"
    );
    let loopback = url.host_str().is_some_and(|s| {
        s.trim_matches(['[', ']'])
            .parse::<std::net::IpAddr>()
            .is_ok_and(|ip| ip.is_loopback())
    });
    ensure!(
        url.scheme() == "https" || (test && loopback && url.scheme() == "http"),
        "论坛需要 HTTPS，隔离测试可用回环地址"
    );
    Ok(url.origin().ascii_serialization())
}
fn name(v: &V, k: &str) -> Api<String> {
    v[k].as_str()
        .map(str::trim)
        .filter(|s| !s.is_empty() && s.chars().count() <= 120 && !s.chars().any(char::is_control))
        .map(str::to_owned)
        .ok_or(PORTAL)
}
impl Portal {
    #[cfg(test)]
    pub(super) fn for_test(origin: &str, client: &str, sub: &str, grant: &str) -> Self {
        Self {
            origin: origin.into(),
            client: client.into(),
            secret: String::new(),
            http: Client::new(),
            allowed: None,
            test_session: Some((sub.into(), grant.into())),
        }
    }

    pub fn load(test: bool) -> anyhow::Result<Self> {
        let client = env_value("WORKBENCH_FORUM_CLIENT_ID")?;
        ensure!(identifier(&client), "论坛 client_id 无效");
        let allowed = match env::var_os("WORKBENCH_TEAM_ALLOWED_SUBS") {
            None => None,
            Some(_) => {
                let set: HashSet<_> = env_value("WORKBENCH_TEAM_ALLOWED_SUBS")?
                    .split(',')
                    .map(|s| s.trim().to_owned())
                    .collect();
                ensure!(set.iter().all(|s| identifier(s)), "团队白名单格式无效");
                Some(set)
            }
        };
        let http = Client::builder()
            .no_proxy()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(Duration::from_secs(5))
            .build()?;
        Ok(Self {
            client,
            allowed,
            http,
            origin: origin(&env_value("WORKBENCH_FORUM_ORIGIN")?, test)?,
            secret: env_value("WORKBENCH_FORUM_CLIENT_SECRET")?,
            #[cfg(test)]
            test_session: None,
        })
    }
    fn post(&self, path: &str, extra: &[(&str, &str)]) -> RequestBuilder {
        let form = form_urlencoded::Serializer::new(String::new())
            .append_pair("client_id", &self.client)
            .append_pair("client_secret", &self.secret)
            .extend_pairs(extra.iter().copied())
            .finish();
        self.http
            .post(format!("{}{}", self.origin, path))
            .header(header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(form)
    }
    async fn fetch(req: RequestBuilder, credential: bool) -> Api<V> {
        let mut res = req
            .header(header::ACCEPT, "application/json")
            .send()
            .await
            .map_err(|_| PORTAL)?;
        match res.status().as_u16() {
            200 => {}
            400 | 401 | 403 if credential => return Err(AUTH),
            _ => return Err(PORTAL),
        }
        let mut data = Vec::new();
        while let Some(part) = res.chunk().await.map_err(|_| PORTAL)? {
            if data.len() + part.len() > 16384 {
                return Err(PORTAL);
            }
            data.extend_from_slice(&part);
        }
        serde_json::from_slice(&data).map_err(|_| PORTAL)
    }
    pub async fn exchange(&self, body: &V) -> Api<Profile> {
        let code = body["code"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 1024 && s.bytes().all(|b| b.is_ascii_graphic()))
            .ok_or(INVALID)?;
        let verifier = body["verifier"]
            .as_str()
            .filter(|s| {
                (43..=128).contains(&s.len())
                    && s.bytes()
                        .all(|b| b.is_ascii_alphanumeric() || b"-._~".contains(&b))
            })
            .ok_or(INVALID)?;
        let auth = Self::fetch(
            self.post(
                "/oauth/token",
                &[
                    ("grant_type", "authorization_code"),
                    ("redirect_uri", CALLBACK),
                    ("code", code),
                    ("code_verifier", verifier),
                ],
            ),
            true,
        )
        .await?;
        if auth["scope"] != "profile"
            || !auth["token_type"]
                .as_str()
                .is_some_and(|t| t.eq_ignore_ascii_case("Bearer"))
        {
            return Err(PORTAL);
        }
        let token = auth["access_token"]
            .as_str()
            .filter(|s| !s.is_empty() && s.len() <= 4096 && s.bytes().all(|x| x.is_ascii_graphic()))
            .ok_or(PORTAL)?;
        let user = Self::fetch(
            self.http
                .get(format!("{}/oauth/userinfo", self.origin))
                .bearer_auth(token),
            true,
        )
        .await?;
        let p = Profile {
            sub: id(&user, "sub").map_err(|_| PORTAL)?,
            grant: id(&user, "grant_id").map_err(|_| PORTAL)?,
            username: name(&user, "preferred_username")?,
            name: name(&user, "name")?,
        };
        if !self.active(&p.sub, &p.grant).await? {
            return Err(AUTH);
        }
        Ok(p)
    }
    pub async fn active(&self, sub: &str, grant: &str) -> Api<bool> {
        if self.allowed.as_ref().is_some_and(|s| !s.contains(sub)) {
            return Err(DENIED);
        }
        #[cfg(test)]
        if let Some((subject, id)) = &self.test_session {
            return Ok(subject == sub && id == grant);
        }
        let status = Self::fetch(
            self.post(
                "/oauth/session-status",
                &[("sub", sub), ("grant_id", grant)],
            ),
            false,
        )
        .await?;
        status["active"].as_bool().ok_or(PORTAL)
    }
}
