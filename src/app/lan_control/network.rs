use std::{io, net::Ipv4Addr};

#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Network {
    pub address: Ipv4Addr,
    pub prefix: u8,
}

impl Network {
    pub fn contains(self, address: Ipv4Addr) -> bool {
        let shift = 32 - self.prefix;
        usable_address(address)
            && (u32::from(self.address) >> shift) == (u32::from(address) >> shift)
    }
}

fn usable_address(address: Ipv4Addr) -> bool {
    address.is_private() || address.is_link_local()
}

#[cfg(windows)]
pub(super) fn available() -> io::Result<Vec<Network>> {
    use windows_sys::Win32::{
        Foundation::{ERROR_BUFFER_OVERFLOW, ERROR_NO_DATA, NO_ERROR},
        NetworkManagement::{
            IpHelper::{
                GAA_FLAG_INCLUDE_GATEWAYS, GAA_FLAG_SKIP_ANYCAST, GAA_FLAG_SKIP_DNS_SERVER,
                GAA_FLAG_SKIP_MULTICAST, GetAdaptersAddresses, IF_TYPE_ETHERNET_CSMACD,
                IF_TYPE_IEEE80211, IP_ADAPTER_ADDRESSES_LH,
            },
            Ndis::IfOperStatusUp,
        },
        Networking::WinSock::{AF_INET, SOCKADDR_IN},
    };

    let mut buffer = vec![0u64; 2048];
    let head = loop {
        let mut size = (buffer.len() * size_of::<u64>()) as u32;
        let head = buffer.as_mut_ptr().cast::<IP_ADAPTER_ADDRESSES_LH>();
        // 使用有对齐的缓冲区，链表和 sockaddr 都在缓冲区有效期内读取。
        let result = unsafe {
            GetAdaptersAddresses(
                AF_INET as u32,
                GAA_FLAG_INCLUDE_GATEWAYS
                    | GAA_FLAG_SKIP_ANYCAST
                    | GAA_FLAG_SKIP_MULTICAST
                    | GAA_FLAG_SKIP_DNS_SERVER,
                std::ptr::null(),
                head,
                &mut size,
            )
        };
        match result {
            NO_ERROR => break head,
            ERROR_NO_DATA => return Ok(Vec::new()),
            ERROR_BUFFER_OVERFLOW => buffer.resize((size as usize).div_ceil(size_of::<u64>()), 0),
            code => return Err(io::Error::from_raw_os_error(code as i32)),
        }
    };

    let mut candidates = Vec::new();
    let mut cursor = head;
    while let Some(adapter) = unsafe { cursor.as_ref() } {
        cursor = adapter.Next;
        if adapter.OperStatus != IfOperStatusUp {
            continue;
        }
        let wired_or_wifi = matches!(adapter.IfType, IF_TYPE_ETHERNET_CSMACD | IF_TYPE_IEEE80211);
        let rank = (
            !wired_or_wifi,
            adapter.FirstGatewayAddress.is_null(),
            adapter.Ipv4Metric,
        );
        let mut address_cursor = adapter.FirstUnicastAddress;
        while let Some(unicast) = unsafe { address_cursor.as_ref() } {
            address_cursor = unicast.Next;
            let sockaddr = unicast.Address.lpSockaddr;
            let prefix = unicast.OnLinkPrefixLength;
            if sockaddr.is_null()
                || unicast.Address.iSockaddrLength < size_of::<SOCKADDR_IN>() as i32
                || !(1..=32).contains(&prefix)
                || unsafe { (*sockaddr).sa_family } != AF_INET
            {
                continue;
            }
            let address = unsafe { (*sockaddr.cast::<SOCKADDR_IN>()).sin_addr.S_un.S_addr };
            let address = Ipv4Addr::from(address.to_ne_bytes());
            if usable_address(address) {
                candidates.push((rank, Network { address, prefix }));
            }
        }
    }
    candidates.sort_by_key(|(rank, _)| *rank);
    Ok(candidates.into_iter().map(|(_, network)| network).collect())
}

#[cfg(not(windows))]
pub(super) fn available() -> io::Result<Vec<Network>> {
    use std::net::{IpAddr, UdpSocket};
    let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0))?;
    // UDP connect 只选择本地路由，不向探测地址发送数据。
    if socket.connect((Ipv4Addr::new(192, 0, 2, 1), 9)).is_err() {
        return Ok(Vec::new());
    }
    match socket.local_addr()?.ip() {
        IpAddr::V4(address) if usable_address(address) => Ok(vec![Network {
            address,
            prefix: 24,
        }]),
        _ => Ok(Vec::new()),
    }
}
