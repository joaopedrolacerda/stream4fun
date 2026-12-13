use crate::error::{CoreError, CoreResult};
use async_trait::async_trait;
use reqwest::Client;
use serde::{Deserialize, Serialize};
use std::time::Duration;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CastDeviceInfo {
    pub id: String,
    pub name: String,
    pub protocol: String,
    pub control_url: String,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CastPlayRequest {
    pub media_url: String,
    pub title: String,
    #[serde(default)]
    pub subtitle_url: Option<String>,
}

/// Open/Closed TV target abstraction: DLNA, Android TV, or future protocols
/// implement this trait without changing the cast controller.
#[async_trait]
pub trait MediaTarget: Send + Sync {
    fn protocol(&self) -> &'static str;
    async fn play(&self, control_url: &str, req: &CastPlayRequest) -> CoreResult<()>;
    async fn stop(&self, control_url: &str) -> CoreResult<()>;
}

/// DLNA / UPnP AVTransport SOAP client.
pub struct DlnaTarget {
    http: Client,
}

impl DlnaTarget {
    pub fn new() -> CoreResult<Self> {
        let http = Client::builder().timeout(Duration::from_secs(10)).build()?;
        Ok(Self { http })
    }

    fn xml_escape(input: &str) -> String {
        input
            .replace('&', "&amp;")
            .replace('<', "&lt;")
            .replace('>', "&gt;")
            .replace('"', "&quot;")
            .replace('\'', "&apos;")
    }

    pub fn build_set_uri_envelope(media_url: &str, title: &str) -> String {
        let escaped_url = Self::xml_escape(media_url);
        let escaped_title = Self::xml_escape(title);
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/">
  <s:Body>
    <u:SetAVTransportURI xmlns:u="urn:schemas-upnp-org:service:AVTransport:1">
      <InstanceID>0</InstanceID>
      <CurrentURI>{escaped_url}</CurrentURI>
      <CurrentURIMetaData>&lt;DIDL-Lite xmlns="urn:schemas-upnp-org:metadata-1-0/DIDL-Lite/" xmlns:dc="http://purl.org/dc/elements/1.1/" xmlns:upnp="urn:schemas-upnp-org:metadata-1-0/upnp/"&gt;&lt;item id="0" parentID="-1" restricted="1"&gt;&lt;dc:title&gt;{escaped_title}&lt;/dc:title&gt;&lt;upnp:class&gt;object.item.videoItem&lt;/upnp:class&gt;&lt;/item&gt;&lt;/DIDL-Lite&gt;</CurrentURIMetaData>
    </u:SetAVTransportURI>
  </s:Body>
</s:Envelope>"#
        )
    }

    pub fn build_simple_action_envelope(action: &str) -> String {
        format!(
            r#"<?xml version="1.0" encoding="utf-8"?>
<s:Envelope xmlns:s="http://schemas.xmlsoap.org/soap/envelope/" s:encodingStyle="http://schemas.xmlsoap.org/soap/encoding/">
  <s:Body>
    <u:{action} xmlns:u="urn:schemas-upnp-org:service:AVTransport:1">
      <InstanceID>0</InstanceID>
      <Speed>1</Speed>
    </u:{action}>
  </s:Body>
</s:Envelope>"#
        )
    }

    async fn send_soap(&self, control_url: &str, action: &str, body: String) -> CoreResult<()> {
        let soap_action = format!("\"urn:schemas-upnp-org:service:AVTransport:1#{action}\"");
        let resp = self
            .http
            .post(control_url)
            .header("Content-Type", "text/xml; charset=\"utf-8\"")
            .header("SOAPACTION", soap_action)
            .body(body)
            .send()
            .await?;

        if !resp.status().is_success() {
            return Err(CoreError::Cast(format!(
                "DLNA {action} failed with status {}",
                resp.status()
            )));
        }
        Ok(())
    }
}

#[async_trait]
impl MediaTarget for DlnaTarget {
    fn protocol(&self) -> &'static str {
        "dlna"
    }

    async fn play(&self, control_url: &str, req: &CastPlayRequest) -> CoreResult<()> {
        let set_uri = Self::build_set_uri_envelope(&req.media_url, &req.title);
        self.send_soap(control_url, "SetAVTransportURI", set_uri)
            .await?;

        let play_body = Self::build_simple_action_envelope("Play");
        self.send_soap(control_url, "Play", play_body).await
    }

    async fn stop(&self, control_url: &str) -> CoreResult<()> {
        let stop_body = Self::build_simple_action_envelope("Stop");
        self.send_soap(control_url, "Stop", stop_body).await
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_valid_dlna_set_uri_soap() {
        let xml = DlnaTarget::build_set_uri_envelope("http://192.168.1.10:8765/media/1", "Test & Movie");
        assert!(xml.contains("SetAVTransportURI"));
        assert!(xml.contains("http://192.168.1.10:8765/media/1"));
        assert!(xml.contains("Test &amp; Movie"));
    }
}
