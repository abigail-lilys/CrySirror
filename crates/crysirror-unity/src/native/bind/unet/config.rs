// SPDX-License-Identifier: MPL-2.0
use super::*;

#[derive(Clone, Default)]
pub(super) struct Settings {
    scalars: BTreeMap<&'static str, Value>,
    paths: BTreeMap<&'static str, String>,
    pub channels: Vec<i32>,
    groups: Vec<Vec<u8>>,
}
impl Settings {
    pub fn int(&self, key: &str, default: i32) -> i32 {
        self.scalars
            .get(key)
            .and_then(|v| v.as_i32().ok())
            .unwrap_or(default)
    }
    pub(super) fn relay_rate(&mut self, rate:i32, factor:f32) {
        if rate>0 {self.scalars.insert("InitialBandwidth",Value::I32(rate));}
        if factor>0. {self.scalars.insert("BandwidthPeakFactor",Value::F32(factor));}
    }
    pub fn bandwidth(&self) -> u64 {
        let configured = self.int("InitialBandwidth", 0) as u32;
        if configured == 0 {
            1_536_000
        } else {
            configured.into()
        }
    }
    pub fn burst(&self) -> u64 {
        let factor = self
            .scalars
            .get("BandwidthPeakFactor")
            .and_then(|v| v.as_f32().ok())
            .unwrap_or(1.0);
        (self.bandwidth() as f64 * factor.max(1.0) as f64) as u64
    }
    pub fn shared_order(&self, channel: i32) -> Option<i32> {
        self.groups
            .iter()
            .find(|g| g.contains(&(channel as u8)))
            .map(|g| g[0] as i32)
    }
    #[cfg(test)]
    pub fn group(&mut self, channels: Vec<u8>) {
        self.groups.push(channels);
    }
    pub fn packet(&self) -> i32 {
        self.int("PacketSize", 1440)
    }
    pub fn encrypted(&self) -> bool {
        self.paths.values().any(|s| !s.is_empty())
    }
}
#[derive(Clone, Default)]
pub(super) struct Topology {
    pub standard: Arc<Settings>,
    pub max: i32,
    pub special: Vec<Arc<Settings>>,
    pools: Settings,
}
#[derive(Clone, Copy, Default)]
pub(super) struct Simulator {
    pub delay: [(i32, i32); 2],
    pub loss: f32,
}

struct Record {
    kind: Kind,
    settings: Arc<Settings>,
    topology: Topology,
    simulator: Simulator,
}
#[derive(Default)]
pub(super) struct Configs {
    next: isize,
    records: BTreeMap<isize, Record>,
}
fn ptr(vm: &mut Runtime, o: &Value) -> R<isize> {
    vm.get_field(o.as_object()?, "m_Ptr")?.as_native_int()
}
impl Configs {
    fn get(&self, vm: &mut Runtime, o: &Value, kind: Kind) -> R<&Record> {
        self.records
            .get(&ptr(vm, o)?)
            .filter(|r| r.kind == kind)
            .ok_or_else(|| host("UNet invalid or disposed configuration"))
    }
    pub fn global(&self, vm: &mut Runtime, o: &Value) -> R<Arc<Settings>> {
        Ok(self.get(vm, o, GlobalConfigInternal)?.settings.clone())
    }
    pub fn topology(&self, vm: &mut Runtime, o: &Value) -> R<Topology> {
        Ok(self.get(vm, o, HostTopologyInternal)?.topology.clone())
    }
    pub fn simulator(&self, vm: &mut Runtime, o: &Value, internal: bool) -> R<Simulator> {
        Ok(self
            .get(
                vm,
                o,
                if internal {
                    ConnectionSimulatorConfigInternal
                } else {
                    ConnectionSimulatorConfig
                },
            )?
            .simulator)
    }
    pub fn call(&mut self, vm: &mut Runtime, kind: Kind, name: &'static str, a: &[Value]) -> Reply {
        match name {
            "InternalCreate" | "InitWrapper" | ".ctor" => {
                if self.records.len() >= 4096 {
                    return Err(host("UNet configuration limit"));
                }
                let modern = name == "InternalCreate";
                let args = if modern { a } else { &a[1..] };
                let mut rec = Record {
                    kind,
                    settings: Arc::default(),
                    topology: Topology::default(),
                    simulator: Simulator::default(),
                };
                match kind {
                    HostTopologyInternal => {
                        rec.topology.standard = self
                            .get(vm, &args[0], ConnectionConfigInternal)?
                            .settings
                            .clone();
                        rec.topology.max = args[1].as_i32()?;
                    }
                    ConnectionSimulatorConfig | ConnectionSimulatorConfigInternal => {
                        let delay = [
                            (args[0].as_i32()?, args[1].as_i32()?),
                            (args[2].as_i32()?, args[3].as_i32()?),
                        ];
                        let loss = args[4].as_f32()?;
                        if delay.iter().any(|&(lo, avg)| lo < 0 || avg < lo)
                            || !(0.0..=100.0).contains(&loss)
                        {
                            return Err(host("invalid UNet simulator parameters"));
                        }
                        rec.simulator = Simulator { delay, loss };
                    }
                    _ => {}
                }
                self.next = self
                    .next
                    .checked_add(1)
                    .ok_or_else(|| host("UNet exhausted handles"))?;
                let handle = Value::NativeInt(self.next);
                if !modern {
                    vm.set_field(a[0].as_object()?, "m_Ptr", handle.clone())?
                }
                self.records.insert(self.next, rec);
                return Ok(modern.then_some(handle));
            }
            "InternalDestroy" | "Dispose" => {
                let id = if name == "Dispose" {
                    ptr(vm, &a[0])?
                } else {
                    a[0].as_native_int()?
                };
                if self.records.get(&id).is_some_and(|r| r.kind != kind) {
                    return Err(host("UNet mismatched handle"));
                }
                self.records.remove(&id);
                if name == "Dispose" {
                    vm.set_field(a[0].as_object()?, "m_Ptr", Value::NativeInt(0))?
                }
                return Ok(None);
            }
            _ => {}
        }
        let id = ptr(vm, &a[0])?;
        if name.starts_with("AddSpecialConnectionConfig") {
            let snapshot = self
                .get(vm, &a[1], ConnectionConfigInternal)?
                .settings
                .clone();
            let topology = &mut self
                .records
                .get_mut(&id)
                .filter(|r| r.kind == kind)
                .ok_or_else(|| host("missing UNet topology"))?
                .topology;
            if topology.special.len() >= 65534 {
                return Err(host("too many special connections"));
            }
            topology.special.push(snapshot);
            return number(topology.special.len() as i32);
        }
        let rec = self
            .records
            .get_mut(&id)
            .filter(|r| r.kind == kind)
            .ok_or_else(|| host("UNet stale configuration"))?;
        let settings = if kind == HostTopologyInternal {
            &mut rec.topology.pools
        } else {
            Arc::make_mut(&mut rec.settings)
        };
        match name {
            "AddChannel" => {
                let qos = a[1].as_i32()?;
                let id = settings.channels.len();
                if !(0..=10).contains(&qos) || id >= 255 {
                    return Err(host("invalid UNet channel"));
                }
                settings.channels.push(qos);
                number(id as i32)
            }
            "get_ChannelSize" => number(settings.channels.len() as i32),
            "GetChannel" => number(
                *settings
                    .channels
                    .get(a[1].as_i32()? as usize)
                    .ok_or_else(|| host("invalid UNet channel index"))?,
            ),
            "MakeChannelsSharedOrder" => {
                let data = vm.byte_array(a[1].as_object()?)?;
                if data.is_empty()
                    || data.len() > settings.channels.len()
                    || data.iter().enumerate().any(|(i, c)| {
                        *c as usize >= settings.channels.len()
                            || !matches!(settings.channels[*c as usize], 0 | 3)
                            || data[..i].contains(c)
                            || settings.groups.iter().any(|g| g.contains(c))
                    })
                {
                    return number(0);
                }
                settings.groups.push(data);
                number(1)
            }
            _ => {
                let key = name
                    .strip_prefix("Init")
                    .or_else(|| name.strip_prefix("set_"))
                    .or_else(|| name.strip_prefix("Set"))
                    .ok_or_else(|| host("invalid UNet property"))?;
                if key.starts_with("SSL") {
                    let path = if a[1].is_null() {
                        String::new()
                    } else {
                        text(vm, &a[1])?
                    };
                    if path.len() > 4096 {
                        return number(4096);
                    }
                    settings.paths.insert(key, path);
                    return number(0);
                }
                if name == "SetPacketSize" && a[1].as_i32()? <= 0 {
                    return number(0);
                }
                if !matches!(a[1], Value::I32(_) | Value::F32(_)) {
                    return Err(host("non-scalar UNet option"));
                }
                if key == "IsAcksLong" {
                    settings.scalars.insert("AcksType", Value::I32(if a[1].as_i32()? != 0 { 2 } else { 1 }));
                } else {
                    settings.scalars.insert(key, a[1].clone());
                }
                Ok((name == "SetPacketSize").then_some(Value::I32(1)))
            }
        }
    }
}

#[cfg(test)]
impl Topology {
    pub(super) fn new_for_test(settings: Settings) -> Self {
        Self {
            standard: Arc::new(settings),
            max: 3,
            ..Self::default()
        }
    }
}
