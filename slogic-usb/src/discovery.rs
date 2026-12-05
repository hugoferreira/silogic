use crate::{Device, Error, PRODUCT_ID, VENDOR_ID};
use futures_util::{
    StreamExt,
    future::{AbortHandle, Abortable},
};
use nusb::{DeviceInfo, MaybeFuture, hotplug::HotplugEvent};

/// A device snapshot sent after startup or a change to the available analyzers.
pub struct DiscoveryUpdate {
    pub devices: Vec<Device>,
    pub notification_error: Option<String>,
}

/// Keeps device discovery active. Dropping it wakes the worker and stops the watch.
pub struct DiscoveryWatch(AbortHandle);

impl Drop for DiscoveryWatch {
    fn drop(&mut self) {
        self.0.abort();
    }
}

fn analyzer(info: DeviceInfo) -> Option<Device> {
    (info.vendor_id() == VENDOR_ID && info.product_id() == PRODUCT_ID).then_some(Device { info })
}

pub fn scan() -> Result<Vec<Device>, Error> {
    Ok(nusb::list_devices()
        .wait()
        .map_err(|error| Error::usb("Scan USB", error))?
        .filter_map(analyzer)
        .collect())
}

/// Watch native USB notifications on a worker thread. Returning false from
/// `notify` stops discovery.
pub fn watch_devices(
    notify: impl FnMut(DiscoveryUpdate) -> bool + Send + 'static,
) -> std::io::Result<DiscoveryWatch> {
    let (stop, registration) = AbortHandle::new_pair();
    std::thread::Builder::new()
        .name("USB discovery".into())
        .spawn(move || {
            let _ = pollster::block_on(Abortable::new(discover(notify), registration));
        })?;
    Ok(DiscoveryWatch(stop))
}

async fn discover(mut notify: impl FnMut(DiscoveryUpdate) -> bool) {
    // Subscribe first so an attachment during enumeration still generates an event.
    let watch = nusb::watch_devices();
    let mut devices = match scan() {
        Ok(devices) => devices,
        Err(error) => {
            notify(DiscoveryUpdate {
                devices: Vec::new(),
                notification_error: Some(error.to_string()),
            });
            return;
        }
    };
    let mut watch = match watch {
        Ok(watch) => watch,
        Err(error) => {
            notify(DiscoveryUpdate {
                devices,
                notification_error: Some(Error::usb("Watch USB connections", error).to_string()),
            });
            return;
        }
    };
    if !notify(DiscoveryUpdate {
        devices: devices.clone(),
        notification_error: None,
    }) {
        return;
    }

    while let Some(event) = watch.next().await {
        match event {
            HotplugEvent::Connected(info) => {
                let Some(device) = analyzer(info) else {
                    continue;
                };
                if devices.iter().any(|known| known.id() == device.id()) {
                    continue;
                }
                devices.push(device);
            }
            HotplugEvent::Disconnected(id) => {
                let Some(index) = devices.iter().position(|device| device.id() == id) else {
                    continue;
                };
                devices.remove(index);
            }
        }
        if !notify(DiscoveryUpdate {
            devices: devices.clone(),
            notification_error: None,
        }) {
            return;
        }
    }
    notify(DiscoveryUpdate {
        devices,
        notification_error: Some("USB connection notifications stopped.".into()),
    });
}
