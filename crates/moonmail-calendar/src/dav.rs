use {
    crate::{Calendar, CalendarApi, Error, Event, Invitation, Window, event::address, http, ical},
    moonmail_network::WriteAccess,
    reqwest::{
        Method,
        blocking::{Client, RequestBuilder},
    },
    roxmltree::{Document, Node},
    secrecy::{ExposeSecret, SecretString},
    url::Url,
};

const DAV: &str = "DAV:";
const CAL: &str = "urn:ietf:params:xml:ns:caldav";
pub struct CalDav {
    client: Client,
    root: Url,
    email: String,
    password: SecretString,
}
impl CalDav {
    pub fn new(root: Url, email: &str, password: SecretString) -> Result<Self, Error> {
        let local = matches!(root.host(),Some(url::Host::Ipv4(ip)) if ip.is_loopback());
        if !(root.scheme() == "https" || root.scheme() == "http" && local)
            || !address(email)
            || !root.username().is_empty()
            || root.password().is_some()
            || root.query().is_some()
            || root.fragment().is_some()
        {
            return Err(Error::Invalid(
                "Invalid CalDAV endpoint or calendar address",
            ));
        }
        Ok(Self {
            client: http::client()?,
            root,
            email: email.into(),
            password,
        })
    }
    fn resolve(&self, base: &Url, href: &str) -> Result<Url, Error> {
        let url = base.join(href)?;
        let apple = self.root.as_str() == "https://caldav.icloud.com/"
            && url.scheme() == "https"
            && url.port().is_none()
            && url
                .host_str()
                .and_then(|h| h.strip_suffix("-caldav.icloud.com"))
                .and_then(|h| h.strip_prefix('p'))
                .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()));
        if (!apple && url.origin() != self.root.origin())
            || !url.username().is_empty()
            || url.password().is_some()
        {
            return Err(Error::Invalid("Unexpected CalDAV origin"));
        }
        Ok(url)
    }
    fn request(&self, method: Method, url: Url) -> RequestBuilder {
        self.client
            .request(method, url)
            .basic_auth(&self.email, Some(self.password.expose_secret()))
    }
    fn xml(
        &self,
        method: &[u8],
        mut url: Url,
        depth: &str,
        body: &str,
    ) -> Result<(Url, String), Error> {
        let method =
            Method::from_bytes(method).map_err(|_| Error::Invalid("Invalid DAV method"))?;
        for _ in 0..5 {
            let request = self
                .request(method.clone(), url.clone())
                .header("Depth", depth)
                .header("Content-Type", "application/xml; charset=utf-8")
                .body(body.to_owned());
            let response = request.send()?;
            if response.status().is_redirection() {
                let href = response
                    .headers()
                    .get("Location")
                    .and_then(|v| v.to_str().ok())
                    .ok_or(Error::Invalid("Missing DAV redirect target"))?;
                url = self.resolve(&url, href)?;
                continue;
            }
            if response.status() != reqwest::StatusCode::MULTI_STATUS {
                return Err(Error::Status(response.status()));
            }
            return Ok((url, http::body(response)?));
        }
        Err(Error::Invalid("Too many DAV redirects"))
    }
    fn props(&self, url: Url, depth: &str, props: &str) -> Result<(Url, String), Error> {
        let body = format!(
            r#"<d:propfind xmlns:d="DAV:" xmlns:c="{CAL}"><d:prop>{props}</d:prop></d:propfind>"#
        );
        self.xml(b"PROPFIND", url, depth, &body)
    }
    fn property_url(
        &self,
        url: Url,
        namespace: &str,
        key: &str,
        query: &str,
    ) -> Result<Url, Error> {
        let (base, xml) = self.props(url, "0", query)?;
        let doc = Document::parse(&xml)?;
        let href = responses(&doc)
            .find_map(|r| {
                prop(r, namespace, key)?
                    .children()
                    .find(|n| n.has_tag_name((DAV, "href")))?
                    .text()
            })
            .ok_or(Error::Invalid("Calendar discovery property missing"))?;
        self.resolve(&base, href)
    }
    fn scheduling(&self, url: &Url) -> Result<(), Error> {
        let r = self.request(Method::OPTIONS, url.clone()).send()?;
        if !r.status().is_success() {
            return Err(Error::Status(r.status()));
        }
        if !r
            .headers()
            .get_all("DAV")
            .iter()
            .filter_map(|v| v.to_str().ok())
            .flat_map(|v| v.split(','))
            .any(|v| v.trim() == "calendar-auto-schedule")
        {
            return Err(Error::Invalid(
                "This server does not advertise automatic invitation delivery",
            ));
        }
        Ok(())
    }
}
fn responses<'a>(doc: &'a Document<'_>) -> impl Iterator<Item = Node<'a, 'a>> {
    doc.root_element()
        .children()
        .filter(|n| n.has_tag_name((DAV, "response")))
}
fn prop<'a>(r: Node<'a, 'a>, ns: &str, key: &str) -> Option<Node<'a, 'a>> {
    r.children()
        .filter(|n| n.has_tag_name((DAV, "propstat")))
        .filter(|p| {
            p.children()
                .find(|n| n.has_tag_name((DAV, "status")))
                .and_then(|n| n.text())
                .and_then(|s| s.split_whitespace().nth(1))
                == Some("200")
        })
        .find_map(|p| {
            p.children()
                .find(|n| n.has_tag_name((DAV, "prop")))?
                .children()
                .find(|n| n.has_tag_name((ns, key)))
        })
}
fn href<'a>(r: Node<'a, 'a>) -> Result<&'a str, Error> {
    r.children()
        .find(|n| n.has_tag_name((DAV, "href")))
        .and_then(|n| n.text())
        .ok_or(Error::Invalid("Missing DAV resource URL"))
}
impl CalendarApi for CalDav {
    type Error = Error;
    fn calendars(&self) -> Result<Vec<Calendar>, Error> {
        let principal = self.property_url(
            self.root.clone(),
            DAV,
            "current-user-principal",
            "<d:current-user-principal/>",
        )?;
        let home = self.property_url(
            principal,
            CAL,
            "calendar-home-set",
            "<c:calendar-home-set/>",
        )?;
        let (base, xml) = self.props(home, "1", "<d:resourcetype/><d:displayname/>")?;
        let doc = Document::parse(&xml)?;
        responses(&doc)
            .filter(|r| {
                prop(*r, DAV, "resourcetype")
                    .is_some_and(|p| p.children().any(|n| n.has_tag_name((CAL, "calendar"))))
            })
            .map(|r| {
                let url = self.resolve(&base, href(r)?)?;
                Ok(Calendar {
                    id: url.into(),
                    name: prop(r, DAV, "displayname")
                        .and_then(|n| n.text())
                        .unwrap_or("Calendar")
                        .into(),
                })
            })
            .collect()
    }
    fn events(&self, calendar: &Calendar, w: &Window) -> Result<Vec<Event>, Error> {
        let from = w.start.format("%Y%m%dT000000Z");
        let to = w.end.format("%Y%m%dT000000Z");
        let query = format!(
            r#"<c:calendar-query xmlns:d="DAV:" xmlns:c="{CAL}"><d:prop><d:getetag/><c:calendar-data><c:expand start="{from}" end="{to}"/></c:calendar-data></d:prop><c:filter><c:comp-filter name="VCALENDAR"><c:comp-filter name="VEVENT"><c:time-range start="{from}" end="{to}"/></c:comp-filter></c:comp-filter></c:filter></c:calendar-query>"#
        );
        let (base, xml) = self.xml(
            b"REPORT",
            self.resolve(&self.root, &calendar.id)?,
            "1",
            &query,
        )?;
        let doc = Document::parse(&xml)?;
        let mut events = Vec::new();
        for r in responses(&doc) {
            let data = prop(r, CAL, "calendar-data")
                .and_then(|n| n.text())
                .ok_or(Error::Invalid("Missing calendar data"))?;
            let id = self.resolve(&base, href(r)?)?;
            let etag = prop(r, DAV, "getetag").and_then(|n| n.text()).unwrap_or("");
            events.extend(ical::events(data, id.as_str(), etag, &self.email)?);
        }
        Ok(events)
    }
    fn invite(&self, _access: &WriteAccess, c: &Calendar, i: &Invitation) -> Result<(), Error> {
        let mut url = self.resolve(&self.root, &c.id)?;
        self.scheduling(&url)?;
        url.path_segments_mut()
            .map_err(|_| Error::Invalid("Invalid calendar URL"))?
            .pop_if_empty()
            .push(&format!("{}.ics", i.uid));
        http::read(
            self.request(Method::PUT, url)
                .header("If-None-Match", "*")
                .header("Content-Type", "text/calendar; charset=utf-8")
                .body(ical::invitation(i, &self.email)),
        )?;
        Ok(())
    }
    fn accept(&self, _access: &WriteAccess, c: &Calendar, e: &Event) -> Result<(), Error> {
        if !e.pending || e.etag.is_empty() {
            return Err(Error::Invalid(
                "Select a pending invitation with a revision",
            ));
        }
        self.scheduling(&self.resolve(&self.root, &c.id)?)?;
        let url = self.resolve(&self.root, &e.id)?;
        let raw = http::read(
            self.request(Method::GET, url.clone())
                .header("If-Match", &e.etag),
        )?;
        let body = ical::accepted(&raw, &self.email)?;
        http::read(
            self.request(Method::PUT, url)
                .header("If-Match", &e.etag)
                .header("Content-Type", "text/calendar; charset=utf-8")
                .body(body),
        )?;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn discovery_credentials_stay_at_original_origin_or_apple_calendar_shard() -> Result<(), Error>
    {
        let apple = CalDav::new(
            "https://caldav.icloud.com/".parse()?,
            "test@me.com",
            "fixture".into(),
        )?;
        assert!(
            apple
                .resolve(&apple.root, "https://p42-caldav.icloud.com/home")
                .is_ok()
        );
        for href in [
            "https://other.example/home",
            "https://p42-caldav.icloud.com.evil.test/",
            "http://p42-caldav.icloud.com/",
            "https://p42-caldav.icloud.com:8443/",
            "https://user@caldav.icloud.com/",
        ] {
            assert!(apple.resolve(&apple.root, href).is_err());
        }
        let other = CalDav::new(
            "https://calendar.example.test/".parse()?,
            "test@example.test",
            "fixture".into(),
        )?;
        assert!(
            other
                .resolve(&other.root, "https://p42-caldav.icloud.com/home")
                .is_err()
        );
        Ok(())
    }
}
