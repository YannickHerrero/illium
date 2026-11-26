//! Wi-Fi panel logic behind the `builtin:wifi` provider: view actions, the
//! network list shown by the view and the profile written for a new network.

#[derive(Debug, PartialEq, Eq)]
pub enum Action {
    Refresh,
    Settings,
    Connect { ssid: String, key: String },
    Disconnect,
    Forget(String),
}

/// The view sends `["verb", "ssid", "key"]`; periodic refreshes send nothing.
pub fn parse(action: &str) -> Result<Action, String> {
    if action.is_empty() {
        return Ok(Action::Refresh);
    }
    let [verb, ssid, key]: [String; 3] =
        serde_json::from_str(action).map_err(|_| "Invalid Wi-Fi action".to_owned())?;
    match verb.as_str() {
        "refresh" => Ok(Action::Refresh),
        "settings" => Ok(Action::Settings),
        "connect" if !ssid.is_empty() => Ok(Action::Connect { ssid, key }),
        "connect" => Err("No network selected.".into()),
        "disconnect" => Ok(Action::Disconnect),
        "forget" => Ok(Action::Forget(ssid)),
        _ => Err("Unknown Wi-Fi action.".into()),
    }
}

/// One network in range, as the scan reports it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Seen {
    pub ssid: String,
    pub signal: u32,
    pub secured: bool,
}

/// Networks in range merged with the saved profiles: the connected one first,
/// then saved ones, then by signal. `current` is the connected SSID, or empty.
pub fn networks(seen: &[Seen], known: &[String], current: &str) -> Vec<serde_json::Value> {
    struct Network {
        ssid: String,
        signal: u32,
        secured: bool,
        available: bool,
    }
    let mut list: Vec<Network> = Vec::new();
    for network in seen.iter().filter(|n| !n.ssid.is_empty()) {
        match list.iter_mut().find(|n| n.ssid == network.ssid) {
            Some(existing) => existing.signal = existing.signal.max(network.signal),
            None => list.push(Network {
                ssid: network.ssid.clone(),
                signal: network.signal,
                secured: network.secured,
                available: true,
            }),
        }
    }
    // The connected network and the saved ones stay listed when a scan misses them.
    let absent = std::iter::once(current)
        .filter(|ssid| !ssid.is_empty())
        .chain(known.iter().map(String::as_str));
    for ssid in absent {
        if !list.iter().any(|n| n.ssid == ssid) {
            list.push(Network {
                ssid: ssid.to_owned(),
                signal: 0,
                secured: true,
                available: ssid == current,
            });
        }
    }
    let is_known = |n: &Network| n.ssid == current || known.contains(&n.ssid);
    list.sort_by(|a, b| {
        (b.ssid == current)
            .cmp(&(a.ssid == current))
            .then(is_known(b).cmp(&is_known(a)))
            .then(b.signal.cmp(&a.signal))
            .then(a.ssid.cmp(&b.ssid))
    });
    list.iter()
        .take(64)
        .map(|n| {
            serde_json::json!({
                "ssid": n.ssid,
                "signal": n.signal.min(100),
                "secured": n.secured,
                "known": is_known(n),
                "connected": n.ssid == current,
                "available": n.available,
            })
        })
        .collect()
}

/// Band of a channel centre frequency in kHz.
pub fn band(khz: u32) -> &'static str {
    match khz / 1000 {
        2400..2500 => "2.4 GHz",
        5150..5900 => "5 GHz",
        5925..7125 => "6 GHz",
        _ => "—",
    }
}

fn escape(text: &str) -> String {
    text.replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;")
        .replace('"', "&quot;")
        .replace('\'', "&apos;")
}

/// WLAN profile for an open network, or a WPA2-Personal one when `key` is set.
pub fn profile_xml(ssid: &str, key: &str) -> Result<String, String> {
    if !(1..=32).contains(&ssid.len()) {
        return Err("The SSID must contain 1 to 32 UTF-8 bytes.".into());
    }
    if !key.is_empty() && !(8..=63).contains(&key.chars().count()) {
        return Err("The WPA2 password must contain 8 to 63 characters.".into());
    }
    let name = escape(ssid);
    let hex: String = ssid.bytes().map(|b| format!("{b:02X}")).collect();
    let security = if key.is_empty() {
        "<authEncryption><authentication>open</authentication><encryption>none</encryption><useOneX>false</useOneX></authEncryption>".to_owned()
    } else {
        format!(
            "<authEncryption><authentication>WPA2PSK</authentication><encryption>AES</encryption><useOneX>false</useOneX></authEncryption>\
             <sharedKey><keyType>passPhrase</keyType><protected>false</protected><keyMaterial>{}</keyMaterial></sharedKey>",
            escape(key)
        )
    };
    Ok(format!(
        "<?xml version=\"1.0\"?><WLANProfile xmlns=\"http://www.microsoft.com/networking/WLAN/profile/v1\">\
         <name>{name}</name><SSIDConfig><SSID><hex>{hex}</hex><name>{name}</name></SSID></SSIDConfig>\
         <connectionType>ESS</connectionType><connectionMode>auto</connectionMode>\
         <MSM><security>{security}</security></MSM></WLANProfile>"
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn seen(ssid: &str, signal: u32, secured: bool) -> Seen {
        Seen {
            ssid: ssid.into(),
            signal,
            secured,
        }
    }

    #[test]
    fn actions_round_trip_names_and_keys() {
        assert_eq!(parse(""), Ok(Action::Refresh));
        assert_eq!(parse(r#"["refresh","",""]"#), Ok(Action::Refresh));
        assert_eq!(
            parse(r#"["connect","Café | \"quoted\"","pass|word\\123"]"#),
            Ok(Action::Connect {
                ssid: "Café | \"quoted\"".into(),
                key: "pass|word\\123".into()
            })
        );
        assert_eq!(
            parse(r#"["forget","Home",""]"#),
            Ok(Action::Forget("Home".into()))
        );
        assert!(parse(r#"["connect","",""]"#).is_err());
        assert!(parse(r#"["connect",42,""]"#).is_err());
        assert!(parse(r#"["connect","a"]"#).is_err());
        assert!(parse(r#"["explode","",""]"#).is_err());
    }

    #[test]
    fn networks_merge_scan_and_profiles() {
        let known = [
            "Home | Café".to_owned(),
            "Work".to_owned(),
            "Maison".to_owned(),
        ];
        let scan = [
            seen("Home | Café", 45, true),
            seen("Home | Café", 89, true),
            seen("Open", 72, false),
            seen("open", 42, true),
            seen("", 99, true),
        ];
        let list = networks(&scan, &known, "Home | Café");
        assert_eq!(list[0]["connected"], true);
        assert_eq!(list[0]["signal"], 89);
        let find = |ssid: &str| list.iter().find(|n| n["ssid"] == ssid).unwrap();
        assert_eq!(find("Open")["secured"], false);
        assert_eq!(find("open")["secured"], true);
        assert_eq!(find("open")["known"], false);
        assert_eq!(find("Maison")["available"], false);
        assert_eq!(find("Maison")["known"], true);
        assert_eq!(list.len(), 5);
        // Saved networks come before unknown ones, whatever the signal.
        assert!(list[..3].iter().all(|n| n["known"] == true));
    }

    #[test]
    fn connected_network_survives_an_empty_scan() {
        let list = networks(&[], &[], "Still connected");
        assert_eq!(list[0]["connected"], true);
        assert_eq!(list[0]["available"], true);
    }

    #[test]
    fn band_comes_from_the_frequency() {
        assert_eq!(band(2_437_000), "2.4 GHz");
        assert_eq!(band(5_180_000), "5 GHz");
        assert_eq!(band(5_955_000), "6 GHz");
        assert_eq!(band(0), "—");
    }

    #[test]
    fn profile_escapes_names_and_keys() {
        let xml = profile_xml("Café & < >", "pass|&word").unwrap();
        assert!(xml.contains("<name>Café &amp; &lt; &gt;</name>"));
        assert!(xml.contains("<hex>436166C3A92026203C203E</hex>"));
        assert!(xml.contains("<keyMaterial>pass|&amp;word</keyMaterial>"));
        assert!(
            profile_xml("Open", "")
                .unwrap()
                .contains("<authentication>open</authentication>")
        );
        assert!(profile_xml("", "").is_err());
        assert!(profile_xml(&"a".repeat(33), "").is_err());
        assert!(profile_xml("Home", "short").is_err());
    }
}
