use std::time::Duration;

use cards_core::Rng;
use iroh::address_lookup::{EndpointInfo, N0_DNS_PKARR_RELAY_PROD, PkarrRelayClient, UserData};
use iroh::{Endpoint, EndpointAddr, EndpointId, SecretKey, TransportAddr};

use super::NetError;
use crate::code::RoomCode;
use crate::guest::reconnect_delay;

const RECORD_TTL_SECS: u32 = 30;
pub const RECORD_REFRESH: Duration = Duration::from_secs(20);
const CLAIM_ATTEMPTS: usize = 5;

/// Maps a room code to the host's endpoint.
pub trait Directory {
    fn publish(
        &self,
        code: RoomCode,
        host: &EndpointAddr,
    ) -> impl Future<Output = Result<(), NetError>>;
    fn resolve(&self, code: RoomCode) -> impl Future<Output = Result<EndpointAddr, NetError>>;
}

/// Room records signed by a code-derived key on n0's public pkarr relay.
#[derive(Clone, Debug)]
pub struct PkarrDirectory {
    client: PkarrRelayClient,
}

fn lobby_key(code: RoomCode) -> SecretKey {
    SecretKey::from_bytes(&code.lobby_secret())
}

impl PkarrDirectory {
    pub fn new(endpoint: &Endpoint) -> Result<PkarrDirectory, NetError> {
        let url: url::Url = N0_DNS_PKARR_RELAY_PROD
            .parse()
            .map_err(|e: url::ParseError| NetError::Publish(e.to_string()))?;
        #[cfg(all(target_family = "wasm", target_os = "unknown"))]
        let client = {
            let _ = endpoint;
            PkarrRelayClient::new(url)
        };
        #[cfg(not(all(target_family = "wasm", target_os = "unknown")))]
        let client = {
            let dns = endpoint
                .dns_resolver()
                .map_err(|e| NetError::Publish(e.to_string()))?
                .clone();
            PkarrRelayClient::new(url, endpoint.tls_config().clone(), dns)
        };
        Ok(PkarrDirectory { client })
    }
}

impl Directory for PkarrDirectory {
    async fn publish(&self, code: RoomCode, host: &EndpointAddr) -> Result<(), NetError> {
        let key = lobby_key(code);
        let packet = room_info(key.public(), host)?
            .to_pkarr_signed_packet(&key, RECORD_TTL_SECS)
            .map_err(|e| NetError::Publish(e.to_string()))?;
        self.client
            .publish(&packet)
            .await
            .map_err(|e| NetError::Publish(e.to_string()))
    }

    async fn resolve(&self, code: RoomCode) -> Result<EndpointAddr, NetError> {
        let packet = self
            .client
            .resolve(lobby_key(code).public())
            .await
            .map_err(|e| NetError::Lookup(e.to_string()))?;
        let info = EndpointInfo::from_pkarr_signed_packet(&packet)
            .map_err(|e| NetError::Lookup(e.to_string()))?;
        room_host(&info)
    }
}

fn room_info(key: EndpointId, host: &EndpointAddr) -> Result<EndpointInfo, NetError> {
    let user_data: UserData = host
        .id
        .to_string()
        .parse()
        .map_err(|e| NetError::Publish(format!("{e}")))?;
    let mut relays = host.relay_urls();
    let first = relays
        .next()
        .ok_or_else(|| NetError::Publish("the host has no relay address".into()))?;
    let mut info = EndpointInfo::new(key)
        .with_user_data(Some(user_data))
        .with_relay_url(first.clone());
    for url in relays {
        info.data.add_relay_url(url.clone());
    }
    Ok(info)
}

fn room_host(info: &EndpointInfo) -> Result<EndpointAddr, NetError> {
    let id = info
        .user_data()
        .ok_or_else(|| NetError::Lookup("record names no host".into()))?
        .as_ref()
        .parse()
        .map_err(|e| NetError::Lookup(format!("{e}")))?;
    Ok(EndpointAddr::from_parts(
        id,
        info.data.relay_urls().cloned().map(TransportAddr::Relay),
    ))
}

/// Picks a code no other host is using and publishes it for `host`.
pub async fn claim_code(
    directory: &impl Directory,
    rng: &mut Rng,
    host: &EndpointAddr,
) -> Result<RoomCode, NetError> {
    let mut last_error = NetError::Publish("no free room code".into());
    for _ in 0..CLAIM_ATTEMPTS {
        let code = RoomCode::generate(rng);
        if directory
            .resolve(code)
            .await
            .is_ok_and(|owner| owner.id != host.id)
        {
            continue;
        }
        match directory.publish(code, host).await {
            Ok(()) => return Ok(code),
            Err(err) => last_error = err,
        }
    }
    Err(last_error)
}

/// Republishes the room record before it expires and keeps retrying; `report` gets the
/// failure of each attempt, and `None` when an attempt succeeds again after a failure.
pub async fn keep_published(
    directory: &impl Directory,
    code: RoomCode,
    endpoint: &Endpoint,
    mut report: impl FnMut(Option<NetError>),
) {
    let mut failures = 0;
    loop {
        let wait = match directory.publish(code, &endpoint.addr()).await {
            Ok(()) => {
                if failures > 0 {
                    report(None);
                }
                failures = 0;
                RECORD_REFRESH
            }
            Err(err) => {
                report(Some(err));
                failures += 1;
                reconnect_delay(failures, 1.0).min(RECORD_REFRESH)
            }
        };
        n0_future::time::sleep(wait).await;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn room_record_round_trip_shares_relay_but_not_direct_address() {
        let code = RoomCode::parse("ABC234").unwrap();
        let key = lobby_key(code);
        let id = SecretKey::from_bytes(&[1; 32]).public();
        let relay = "https://relay.example/".parse().unwrap();
        let expected = EndpointAddr::new(id).with_relay_url(relay);
        let host = expected
            .clone()
            .with_ip_addr("192.0.2.1:443".parse().unwrap());
        let packet = room_info(key.public(), &host)
            .unwrap()
            .to_pkarr_signed_packet(&key, RECORD_TTL_SECS)
            .unwrap();
        let info = EndpointInfo::from_pkarr_signed_packet(&packet).unwrap();

        assert_eq!(room_host(&info), Ok(expected));
        assert_eq!(info.user_data().unwrap().as_ref(), id.to_string());
        assert_eq!(info.data.ip_addrs().count(), 0);
    }

    #[test]
    fn legacy_record_resolves_but_new_room_cannot_publish_without_a_relay() {
        let id = SecretKey::from_bytes(&[1; 32]).public();
        let key = lobby_key(RoomCode::parse("ABC234").unwrap()).public();
        let legacy = EndpointInfo::new(key).with_user_data(Some(id.to_string().parse().unwrap()));
        let host = EndpointAddr::new(id);

        assert_eq!(room_host(&legacy), Ok(host.clone()));
        assert!(matches!(room_info(key, &host), Err(NetError::Publish(_))));
    }
}
