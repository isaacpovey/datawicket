use datawicket_core::connection::ConnectionId;
use datawicket_secrets::{SavedPassword, Secrets};
use secrecy::ExposeSecret;

pub async fn keeps_passwords_apart(secrets: &dyn Secrets) {
    let [shop, activity] = [ConnectionId::generate(), ConnectionId::generate()];
    assert!(secrets.get(shop).await.unwrap().is_none());
    for (connection, password) in [(shop, "first"), (shop, "sécond"), (activity, "other")] {
        secrets
            .set(SavedPassword {
                connection,
                password: password.into(),
            })
            .await
            .unwrap();
    }
    let saved = secrets.get(shop).await.unwrap().unwrap();
    assert_eq!(saved.expose_secret(), "sécond");

    secrets.delete(shop).await.unwrap();
    secrets.delete(shop).await.unwrap();
    assert!(secrets.get(shop).await.unwrap().is_none());
    let kept = secrets.get(activity).await.unwrap().unwrap();
    assert_eq!(kept.expose_secret(), "other");
    secrets.delete(activity).await.unwrap();
}
