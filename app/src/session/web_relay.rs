use iroh::address_lookup::{
    AddressLookup, AddressLookupBuilder, AddressLookupBuilderError, EndpointData, EndpointInfo,
    Error, Item, PkarrPublisher, PkarrResolver,
};
use iroh::endpoint::{Builder, default_relay_mode};
use iroh::{Endpoint, EndpointId, RelayMap, RelayMode, RelayUrl, TransportAddr};
use n0_future::{StreamExt, boxed::BoxStream};

pub(super) fn configure(builder: Builder) -> Builder {
    let relays = RelayMap::empty();
    for config in default_relay_mode().relay_map().relays::<Vec<_>>() {
        let config = match canonical_relay(&config.url) {
            Some(url) => {
                let mut config = (*config).clone();
                config.url = url;
                config.into()
            }
            None => config,
        };
        relays.insert(config.url.clone(), config);
    }
    builder
        .relay_mode(RelayMode::Custom(relays))
        .clear_address_lookup()
        .address_lookup(PkarrPublisher::n0_dns())
        .address_lookup(BrowserLookup)
}

#[derive(Debug)]
struct BrowserLookup;

impl AddressLookupBuilder for BrowserLookup {
    fn into_address_lookup(
        self,
        endpoint: &Endpoint,
    ) -> Result<impl AddressLookup, AddressLookupBuilderError> {
        Ok(CanonicalLookup(
            PkarrResolver::n0_dns().into_address_lookup(endpoint)?,
        ))
    }
}

#[derive(Debug)]
struct CanonicalLookup<T>(T);

impl<T: AddressLookup> AddressLookup for CanonicalLookup<T> {
    fn resolve(&self, id: EndpointId) -> Option<BoxStream<Result<Item, Error>>> {
        let results = self.0.resolve(id)?;
        Some(Box::pin(results.map(|result| result.map(canonical_item))))
    }
}

fn canonical_item(item: Item) -> Item {
    if !item.relay_urls().any(|url| relay_domain(url).is_some()) {
        return item;
    }
    let mut data = EndpointData::new(
        item.addrs()
            .map(|addr| match addr {
                TransportAddr::Relay(url) => {
                    TransportAddr::Relay(canonical_relay(url).unwrap_or_else(|| url.clone()))
                }
                _ => addr.clone(),
            })
            .collect(),
    );
    data.set_user_data(item.user_data());
    Item::new(
        EndpointInfo::from_parts(item.endpoint_id(), data),
        item.provenance(),
        item.last_updated(),
    )
}

fn relay_domain(url: &RelayUrl) -> Option<&str> {
    url.domain()?
        .strip_suffix('.')
        .filter(|host| !host.is_empty())
}

fn canonical_relay(url: &RelayUrl) -> Option<RelayUrl> {
    let host = relay_domain(url)?;
    let mut canonical = (**url).clone();
    // WebKit rejects the relay certificate when the URL host ends in a DNS root dot.
    canonical
        .set_host(Some(host))
        .expect("a relay domain without the DNS root dot is valid");
    Some(canonical.into())
}
