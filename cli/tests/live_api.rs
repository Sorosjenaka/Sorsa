use serde_json::Value;
use sorsa_lens::api::ApiClient;

const HANDLES: &[&str] = &[
    "VitalikButerin",
    "lookonchain",
    "garyvee",
    "roham",
    "nic_carter",
    "cz_binance",
    "KaiaChain",
    "pviumapp",
    "TurnerNovak",
    "LarkDavis",
];

async fn raw_lookup(handle: &str) -> Value {
    let client = reqwest::Client::builder()
        .user_agent("sorsa-lens-test/1.0")
        .build()
        .unwrap();
    let suggest: Value = client
        .get(format!(
            "https://api.sorsa.io/v1/accounts/suggest?query={handle}"
        ))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    let account = suggest["accounts"]
        .as_array()
        .unwrap()
        .iter()
        .find(|item| {
            item["screen_name"]
                .as_str()
                .unwrap_or("")
                .eq_ignore_ascii_case(handle)
                && item["twitter_account"] != true
        })
        .cloned()
        .expect("exact match");
    let id = account["id"].as_str().unwrap();
    let profile: Value = client
        .get(format!("https://api.sorsa.io/v1/accounts/{id}"))
        .send()
        .await
        .unwrap()
        .json()
        .await
        .unwrap();
    profile
}

#[tokio::test]
#[ignore = "hits the live Sorsa API"]
async fn live_lookup_matches_raw_api_for_ten_accounts() {
    let client = ApiClient::new(2, 200).unwrap();
    for handle in HANDLES {
        let raw = raw_lookup(handle).await;
        let record = client.lookup(handle).await.expect("lookup");
        assert_eq!(record.status, "ok", "{handle}");
        assert_eq!(
            record.score_value.as_ref(),
            raw.get("score_value"),
            "{handle} score_value"
        );
        assert_eq!(
            record.score_delta.as_ref(),
            raw.get("score_delta"),
            "{handle} score_delta"
        );
        let raw_tags: Vec<String> = raw["tags"]
            .as_array()
            .unwrap()
            .iter()
            .filter_map(|v| v.as_str().map(|s| s.to_string()))
            .collect();
        assert_eq!(record.tags, raw_tags, "{handle} tags");
        assert_eq!(
            record.screen_name.as_deref(),
            raw["screen_name"].as_str(),
            "{handle} screen_name"
        );
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
    }
}
