use super::*;
pub struct Postmark {
    endpoint: url::Url,
    http: reqwest::Client,
}
impl Postmark {
    pub fn new(endpoint: url::Url) -> Result<Self> {
        if !(endpoint.as_str() == "https://api.postmarkapp.com/"
            || endpoint.scheme() == "http"
                && matches!(
                    endpoint.host_str(),
                    Some("localhost" | "127.0.0.1" | "[::1]")
                ))
        {
            return Err(invalid("expected Postmark or local test endpoint"));
        }
        let http = reqwest::Client::builder()
            .redirect(reqwest::redirect::Policy::none())
            .timeout(std::time::Duration::from_secs(8))
            .build()
            .map_err(invalid)?;
        Ok(Self { endpoint, http })
    }
    async fn info(&self, token: &str, path: &str, query: &[(&str, &str)]) -> Outcome<Value> {
        self.http
            .get(self.endpoint.join(path).expect("provider path"))
            .header("Accept", "application/json")
            .header("X-Postmark-Server-Token", token)
            .query(query)
            .send()
            .await
            .map_err(|_| Failure::Retry("Postmark lookup unavailable".into()))?
            .error_for_status()
            .map_err(|_| Failure::Retry("Postmark lookup rejected".into()))?
            .json()
            .await
            .map_err(|_| Failure::Retry("invalid Postmark response".into()))
    }
    fn parse_stream(v: &Value) -> Option<ProviderStream> {
        if !v["ArchivedAt"].is_null() {
            return None;
        }
        let class = match v["MessageStreamType"].as_str()? {
            "Transactional" => Class::Transactional,
            "Broadcasts"
                if v["SubscriptionManagementConfiguration"]["UnsubscribeHandlingType"]
                    == "Postmark" =>
            {
                Class::Marketing
            }
            _ => return None,
        };
        let id = v["ID"].as_str()?.to_owned();
        Some(ProviderStream {
            id,
            name: v["Name"]
                .as_str()
                .unwrap_or_else(|| v["ID"].as_str().expect("parsed ID"))
                .to_owned(),
            class,
        })
    }
}
#[async_trait]
impl EmailAdapter for Postmark {
    fn key(&self) -> &str {
        "postmark"
    }
    fn receipt<'a>(&self, payload: &'a Value) -> Result<Option<Receipt<'a>>> {
        let field = |key: &str| {
            payload[key]
                .as_str()
                .filter(|s| !s.is_empty())
                .ok_or_else(|| invalid("invalid Postmark receipt"))
        };
        let stream = field("MessageStream")?;
        let (event, time) = match field("RecordType")? {
            "SubscriptionChange" => (
                EmailEvent::Subscription {
                    address: field("Recipient")?,
                    suppressed: payload["SuppressSending"]
                        .as_bool()
                        .ok_or_else(|| invalid("invalid subscription change"))?,
                },
                "ChangedAt",
            ),
            kind @ ("Delivery" | "Bounce" | "Open") => {
                let Some(id) = payload["Metadata"]["clickman_release"].as_str() else {
                    return Ok(None);
                };
                let (status, time) = match kind {
                    "Delivery" => (DeliveryStatus::Delivered, "DeliveredAt"),
                    "Bounce" => (DeliveryStatus::Bounced, "BouncedAt"),
                    _ => (DeliveryStatus::Opened, "ReceivedAt"),
                };
                (
                    EmailEvent::Message {
                        release: id.parse().map_err(|_| invalid("invalid release"))?,
                        provider_id: field("MessageID")?,
                        status,
                    },
                    time,
                )
            }
            _ => return Err(invalid("unsupported receipt type")),
        };
        let at = serde_json::from_value(payload[time].clone())
            .map_err(|_| invalid("invalid receipt time"))?;
        Ok(Some(Receipt { stream, at, event }))
    }
    async fn streams(&self, token: &str) -> Outcome<Vec<ProviderStream>> {
        let list = self.info(token, "/message-streams", &[]).await?;
        Ok(list["MessageStreams"]
            .as_array()
            .ok_or_else(|| Failure::Permanent("invalid stream list".into()))?
            .iter()
            .filter_map(Self::parse_stream)
            .collect())
    }
    async fn check_recipient(&self, token: &str, stream: &Stream, address: &str) -> Outcome<()> {
        let meta = self
            .info(
                token,
                &format!("/message-streams/{}", stream.external_id),
                &[],
            )
            .await?;
        if !Self::parse_stream(&meta)
            .is_some_and(|s| s.id == stream.external_id && s.class == stream.class)
        {
            return Err(Failure::Permanent(
                "provider stream is unavailable or changed type".into(),
            ));
        }
        let path = format!("/message-streams/{}", stream.external_id);
        let suppressions = self
            .info(
                token,
                &format!("{path}/suppressions/dump"),
                &[("EmailAddress", address)],
            )
            .await?;
        if !suppressions["Suppressions"]
            .as_array()
            .ok_or_else(|| Failure::Retry("invalid suppression response".into()))?
            .is_empty()
        {
            return Err(Failure::Skipped("suppressed by Postmark".into()));
        }
        Ok(())
    }
    async fn send(
        &self,
        token: &str,
        stream: &Stream,
        release: Uuid,
        address: &str,
        data: &Value,
    ) -> Outcome<String> {
        let text = data["text"]
            .as_str()
            .ok_or_else(|| Failure::Permanent("release has no text".into()))?;
        let marketing = stream.class == Class::Marketing;
        let footer = if marketing {
            "\n\nUnsubscribe: {{{ pm:unsubscribe }}}"
        } else {
            ""
        };
        let mut body = json!({"From":data["from"],"ReplyTo":data["reply_to"],"To":address,"Subject":data["subject"],
            "TextBody":format!("{text}{footer}"),"MessageStream":stream.external_id,
            "Metadata":{"clickman_release":release},"TrackOpens":false,"TrackLinks":"None"});
        if let Some(html) = data["html"].as_str() {
            body["HtmlBody"] = if marketing {
                let end = html.strip_suffix("</body></html>");
                let html = end.unwrap_or(html);
                let close = if end.is_some() { "</body></html>" } else { "" };
                json!(format!(
                    "{html}<p><a href=\"{{{{{{ pm:unsubscribe }}}}}}\">Unsubscribe</a></p>{close}"
                ))
            } else {
                json!(html)
            };
        }
        let response = self
            .http
            .post(self.endpoint.join("/email").expect("Postmark URL"))
            .header("X-Postmark-Server-Token", token)
            .json(&body)
            .send()
            .await
            .map_err(|e| {
                if e.is_connect() {
                    Failure::Retry("connection failed".into())
                } else {
                    Failure::Uncertain("send response lost".into())
                }
            })?;
        let status = response.status();
        if status.as_u16() == 429 {
            return Err(Failure::Retry("Postmark rate limit".into()));
        }
        if status.is_client_error() {
            return Err(Failure::Permanent(format!(
                "Postmark refused the submission ({status})"
            )));
        }
        if !status.is_success() {
            return Err(Failure::Uncertain(format!(
                "Postmark acceptance unknown ({status})"
            )));
        }
        let reply: Value = response
            .json()
            .await
            .map_err(|_| Failure::Uncertain("invalid send receipt".into()))?;
        if reply["ErrorCode"] != 0 {
            return Err(Failure::Permanent("Postmark rejected the message".into()));
        }
        reply["MessageID"]
            .as_str()
            .filter(|s| !s.is_empty())
            .map(str::to_owned)
            .ok_or_else(|| Failure::Uncertain("Postmark receipt has no ID".into()))
    }
}
