//! The process-wide rustls crypto provider.

/// Installs aws-lc-rs as the process default crypto provider, once.
///
/// `reqwest` is built with `rustls-no-provider`, so it names no provider of its
/// own and refuses to build a client until one is installed. Every client in the
/// process draws on this one, including the clients rig builds inside its own
/// provider clients, which no caller here routes through a builder. So this is
/// a process-level choke point rather than an argument threaded to each client.
///
/// The provider is aws-lc-rs because it has post-quantum key exchange and ring
/// does not. A client offers the hybrid X25519MLKEM768 key share first.
///
/// Idempotent, and safe to call from any entry point: a second call, or a race
/// lost to another installer, leaves the process with a provider either way.
pub fn install_crypto_provider() {
    static INSTALLED: std::sync::Once = std::sync::Once::new();
    INSTALLED.call_once(|| {
        let _ = rustls::crypto::aws_lc_rs::default_provider().install_default();
    });
}

#[cfg(test)]
mod tests {
    #[test]
    fn the_installed_provider_offers_the_hybrid_post_quantum_share_first() {
        super::install_crypto_provider();
        let provider = rustls::crypto::CryptoProvider::get_default().expect("a provider is installed above");
        let first = provider
            .kx_groups
            .first()
            .expect("the provider has key exchange groups");
        assert_eq!(first.name(), rustls::NamedGroup::X25519MLKEM768);
    }
}
