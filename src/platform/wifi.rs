//! Windows side of the `builtin:wifi` provider: the wireless interface, its
//! connection, the saved profiles and the networks in range, read through the
//! WLAN API. Nothing here starts a process: every launch of `netsh.exe` makes
//! Windows paint its activation watermark again for about a second.
use crate::wifi::{self, Action, Seen};
use std::{
    net::{IpAddr, Ipv4Addr, Ipv6Addr},
    time::Duration,
};
use windows::{
    Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, HANDLE, WIN32_ERROR},
        NetworkManagement::{IpHelper::*, WiFi::*},
        Networking::WinSock::{
            AF_INET, AF_INET6, AF_UNSPEC, SOCKADDR_IN, SOCKADDR_IN6, SOCKET_ADDRESS,
        },
    },
    core::{GUID, HSTRING, PCWSTR},
};

fn check(code: u32) -> Result<(), String> {
    WIN32_ERROR(code).ok().map_err(|e| e.message())
}
fn ssid(raw: &DOT11_SSID) -> String {
    String::from_utf8_lossy(&raw.ucSSID[..(raw.uSSIDLength as usize).min(32)]).into_owned()
}
fn text(wide: &[u16]) -> String {
    let end = wide.iter().position(|&c| c == 0).unwrap_or(wide.len());
    String::from_utf16_lossy(&wide[..end])
}

struct Connection {
    ssid: String,
    bssid: [u8; 6],
    signal: u32,
    /// Receive rate in kbit/s.
    rate: u32,
}

struct Client(HANDLE);
impl Drop for Client {
    fn drop(&mut self) {
        unsafe { WlanCloseHandle(self.0, None) };
    }
}
impl Client {
    fn open() -> Result<Self, String> {
        let mut version = 0;
        let mut handle = HANDLE::default();
        check(unsafe { WlanOpenHandle(2, None, &mut version, &mut handle) })?;
        Ok(Self(handle))
    }
    fn interfaces(&self) -> Result<Vec<WLAN_INTERFACE_INFO>, String> {
        let mut list = std::ptr::null_mut();
        check(unsafe { WlanEnumInterfaces(self.0, None, &mut list) })?;
        // SAFETY: on success the list holds dwNumberOfItems entries until freed.
        unsafe {
            let items = std::slice::from_raw_parts(
                &raw const (*list).InterfaceInfo as *const WLAN_INTERFACE_INFO,
                (*list).dwNumberOfItems as usize,
            )
            .to_vec();
            WlanFreeMemory(list as _);
            Ok(items)
        }
    }
    fn connection(&self, interface: &GUID) -> Option<Connection> {
        let mut size = 0;
        let mut data = std::ptr::null_mut();
        check(unsafe {
            WlanQueryInterface(
                self.0,
                interface,
                wlan_intf_opcode_current_connection,
                None,
                &mut size,
                &mut data,
                None,
            )
        })
        .ok()?;
        // SAFETY: this opcode returns one WLAN_CONNECTION_ATTRIBUTES.
        let attributes = unsafe {
            let attributes = *(data as *const WLAN_CONNECTION_ATTRIBUTES);
            WlanFreeMemory(data);
            attributes
        };
        let association = attributes.wlanAssociationAttributes;
        (attributes.isState == wlan_interface_state_connected).then(|| Connection {
            ssid: ssid(&association.dot11Ssid),
            bssid: association.dot11Bssid,
            signal: association.wlanSignalQuality.min(100),
            rate: association.ulRxRate,
        })
    }
    fn profiles(&self, interface: &GUID) -> Result<Vec<String>, String> {
        let mut list = std::ptr::null_mut();
        check(unsafe { WlanGetProfileList(self.0, interface, None, &mut list) })?;
        // SAFETY: on success the list holds dwNumberOfItems entries until freed.
        unsafe {
            let names = std::slice::from_raw_parts(
                &raw const (*list).ProfileInfo as *const WLAN_PROFILE_INFO,
                (*list).dwNumberOfItems as usize,
            )
            .iter()
            .take(128)
            .map(|profile| text(&profile.strProfileName))
            .collect();
            WlanFreeMemory(list as _);
            Ok(names)
        }
    }
    fn scan(&self, interface: &GUID) -> Result<Vec<Seen>, String> {
        let mut list = std::ptr::null_mut();
        check(unsafe { WlanGetAvailableNetworkList(self.0, interface, 0, None, &mut list) })?;
        // SAFETY: on success the list holds dwNumberOfItems entries until freed.
        unsafe {
            let seen = std::slice::from_raw_parts(
                &raw const (*list).Network as *const WLAN_AVAILABLE_NETWORK,
                (*list).dwNumberOfItems as usize,
            )
            .iter()
            .map(|network| Seen {
                ssid: ssid(&network.dot11Ssid),
                signal: network.wlanSignalQuality,
                secured: network.bSecurityEnabled.as_bool(),
            })
            .collect();
            WlanFreeMemory(list as _);
            Ok(seen)
        }
    }
    /// Channel centre frequency in kHz of the access point with this address.
    fn frequency(&self, interface: &GUID, bssid: [u8; 6]) -> Option<u32> {
        let mut list = std::ptr::null_mut();
        check(unsafe {
            WlanGetNetworkBssList(
                self.0,
                interface,
                None,
                dot11_BSS_type_any,
                false,
                None,
                &mut list,
            )
        })
        .ok()?;
        // SAFETY: on success the list holds dwNumberOfItems entries until freed.
        unsafe {
            let frequency = std::slice::from_raw_parts(
                &raw const (*list).wlanBssEntries as *const WLAN_BSS_ENTRY,
                (*list).dwNumberOfItems as usize,
            )
            .iter()
            .find(|entry| entry.dot11Bssid == bssid)
            .map(|entry| entry.ulChCenterFrequency);
            WlanFreeMemory(list as _);
            frequency
        }
    }
    fn add_profile(&self, interface: &GUID, name: &str, key: &str) -> Result<(), String> {
        let xml = HSTRING::from(wifi::profile_xml(name, key)?);
        let mut reason = 0;
        let code = unsafe {
            WlanSetProfile(
                self.0,
                interface,
                WLAN_PROFILE_USER,
                &xml,
                PCWSTR::null(),
                true,
                None,
                &mut reason,
            )
        };
        if code == 0 {
            return Ok(());
        }
        let mut buffer = [0u16; 256];
        // The binding takes a shared slice although the call writes the text into it.
        #[allow(clippy::unnecessary_mut_passed)]
        if reason != 0 && unsafe { WlanReasonCodeToString(reason, &mut buffer, None) } == 0 {
            return Err(text(&buffer));
        }
        check(code)
    }
    fn connect(
        &self,
        interface: &GUID,
        name: &str,
        key: &str,
        known: &[String],
    ) -> Result<(), String> {
        if !key.is_empty() || !known.iter().any(|k| k == name) {
            self.add_profile(interface, name, key)?;
        }
        let profile = HSTRING::from(name);
        let parameters = WLAN_CONNECTION_PARAMETERS {
            wlanConnectionMode: wlan_connection_mode_profile,
            strProfile: PCWSTR(profile.as_ptr()),
            pDot11Ssid: std::ptr::null_mut(),
            pDesiredBssidList: std::ptr::null_mut(),
            dot11BssType: dot11_BSS_type_infrastructure,
            dwFlags: 0,
        };
        check(unsafe { WlanConnect(self.0, interface, &parameters, None) })?;
        // WlanConnect only acknowledges the request: wait for the association itself.
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(700));
            if self.connection(interface).is_some_and(|c| c.ssid == name) {
                return Ok(());
            }
        }
        Err("Connection not confirmed. Check the password or open Windows Settings (WPA3/enterprise).".into())
    }
    fn disconnect(&self, interface: &GUID) -> Result<(), String> {
        check(unsafe { WlanDisconnect(self.0, interface, None) })?;
        for _ in 0..6 {
            std::thread::sleep(Duration::from_millis(300));
            if self.connection(interface).is_none() {
                break;
            }
        }
        Ok(())
    }
    fn apply(&self, interface: &GUID, action: Action, known: &[String]) -> Result<(), String> {
        match action {
            Action::Refresh => Ok(()),
            Action::Settings => super::native::shortcut("ms-settings:network-wifi"),
            Action::Connect { ssid, key } => self.connect(interface, &ssid, &key, known),
            Action::Disconnect => self.disconnect(interface),
            Action::Forget(name) if name.is_empty() => Ok(()),
            Action::Forget(name) => {
                check(unsafe { WlanDeleteProfile(self.0, interface, &HSTRING::from(name), None) })
            }
        }
    }
}

unsafe fn address(socket: &SOCKET_ADDRESS) -> Option<IpAddr> {
    let pointer = socket.lpSockaddr;
    if pointer.is_null() {
        return None;
    }
    // SAFETY: the family names the structure the adapter list stored here.
    unsafe {
        match (*pointer).sa_family {
            AF_INET => Some(IpAddr::V4(Ipv4Addr::from(
                (*(pointer as *const SOCKADDR_IN))
                    .sin_addr
                    .S_un
                    .S_addr
                    .to_ne_bytes(),
            ))),
            AF_INET6 => Some(IpAddr::V6(Ipv6Addr::from(
                (*(pointer as *const SOCKADDR_IN6)).sin6_addr.u.Byte,
            ))),
            _ => None,
        }
    }
}
/// Address, gateway and DNS servers of the adapter, each `None` when it has none.
fn addresses(interface: &GUID) -> Option<[Option<String>; 3]> {
    let flags = GAA_FLAG_INCLUDE_GATEWAYS | GAA_FLAG_SKIP_ANYCAST | GAA_FLAG_SKIP_MULTICAST;
    let mut size = 16 * 1024u32;
    let mut buffer = Vec::<u64>::new();
    loop {
        buffer.resize(size as usize / 8 + 1, 0);
        let code = unsafe {
            GetAdaptersAddresses(
                u32::from(AF_UNSPEC.0),
                flags,
                None,
                Some(buffer.as_mut_ptr() as _),
                &mut size,
            )
        };
        if code != ERROR_BUFFER_OVERFLOW.0 {
            check(code).ok()?;
            break;
        }
    }
    let wanted = format!("{{{interface:?}}}");
    let mut adapter = buffer.as_ptr() as *const IP_ADAPTER_ADDRESSES_LH;
    // SAFETY: the buffer holds a linked list of adapters written by the call above.
    unsafe {
        while !adapter.is_null() {
            let name = (*adapter).AdapterName.to_string().unwrap_or_default();
            if !name.eq_ignore_ascii_case(&wanted) {
                adapter = (*adapter).Next;
                continue;
            }
            let mut unicast = Vec::new();
            let mut item = (*adapter).FirstUnicastAddress;
            while !item.is_null() {
                unicast.extend(address(&(*item).Address));
                item = (*item).Next;
            }
            let mut gateways = Vec::new();
            let mut item = (*adapter).FirstGatewayAddress;
            while !item.is_null() {
                gateways.extend(address(&(*item).Address));
                item = (*item).Next;
            }
            let mut dns = Vec::new();
            let mut item = (*adapter).FirstDnsServerAddress;
            while !item.is_null() {
                dns.extend(address(&(*item).Address).map(|a| a.to_string()));
                item = (*item).Next;
            }
            let ip = unicast.iter().find(|a| a.is_ipv4()).or(unicast.first());
            return Some([
                ip.map(IpAddr::to_string),
                gateways.first().map(IpAddr::to_string),
                (!dns.is_empty()).then(|| dns.join(", ")),
            ]);
        }
    }
    None
}

fn fill(data: &mut serde_json::Value, action: &str) -> Result<(), String> {
    let action = wifi::parse(action)?;
    let client = Client::open()?;
    let interfaces = client.interfaces()?;
    let Some(interface) = interfaces
        .iter()
        .find(|i| i.isState == wlan_interface_state_connected)
        .or(interfaces.first())
        .map(|i| i.InterfaceGuid)
    else {
        data["status"] = "No Wi-Fi adapter available".into();
        return Ok(());
    };
    let known = client.profiles(&interface)?;
    let applied = client.apply(&interface, action, &known);
    let known = client.profiles(&interface)?;
    let connection = client.connection(&interface);
    data["interface_guid"] = format!("{interface:?}").into();
    let current = connection.as_ref().map_or("", |c| c.ssid.as_str());
    data["networks"] = wifi::networks(&client.scan(&interface)?, &known, current).into();
    if let Some(connection) = &connection {
        data["connected"] = true.into();
        data["ssid"] = connection.ssid.as_str().into();
        data["signal"] = connection.signal.into();
        data["rate"] = (f64::from(connection.rate) / 1000.0).into();
        data["status"] = format!("Connected to Wi-Fi · Signal {}%", connection.signal).into();
        if connection.rate > 0 {
            data["link_rate"] = format!("{} Mbps", (connection.rate + 500) / 1000).into();
        }
        if let Some(frequency) = client.frequency(&interface, connection.bssid) {
            data["band"] = wifi::band(frequency).into();
        }
        if let Some(found) = addresses(&interface) {
            for (field, value) in ["ip", "gateway", "dns"].into_iter().zip(found) {
                if let Some(value) = value {
                    data[field] = value.into();
                }
            }
        }
    }
    applied
}

pub fn query(action: Option<&str>) -> Result<String, String> {
    let mut data = serde_json::json!({
        "connected": false,
        "ssid": "",
        "signal": 0,
        "rate": 0.0,
        "band": "—",
        "interface_guid": "",
        "ip": "—",
        "gateway": "—",
        "dns": "—",
        "link_rate": "—",
        "status": "Wi-Fi disconnected",
        "networks": [],
        "error": "",
    });
    if let Err(error) = fill(&mut data, action.unwrap_or_default()) {
        data["error"] = error.into();
    }
    Ok(data.to_string())
}
