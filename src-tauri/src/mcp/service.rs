use std::{fs, io, num::NonZeroU16, path::Path, sync::Arc};

use serde::{Deserialize, Serialize};

use super::{ConnectionInfo, DesktopDraft, Server};
use crate::{network::Shared, write_data_file};

const FILE: &str = "mcp.json";

#[derive(Clone, Copy, Deserialize, Serialize)]
#[serde(default)]
struct Preferences {
    enabled: bool,
    port: NonZeroU16,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            enabled: false,
            port: NonZeroU16::new(8765).unwrap(),
        }
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    port: NonZeroU16,
    auto_start: bool,
    connection: Option<ConnectionInfo>,
    error: Option<String>,
}

#[derive(Default)]
pub struct Service {
    preferences: Preferences,
    server: Option<Server>,
    error: Option<String>,
}

impl Service {
    pub fn load(data: &Path) -> Self {
        let preferences = match fs::read(data.join(FILE)) {
            Ok(bytes) => serde_json::from_slice(&bytes).map_err(|error| error.to_string()),
            Err(error) if error.kind() == io::ErrorKind::NotFound => Ok(Preferences::default()),
            Err(error) => Err(error.to_string()),
        };
        match preferences {
            Ok(preferences) => Self {
                preferences,
                ..Self::default()
            },
            Err(error) => Self {
                error: Some(format!("无法读取 MCP 启动设置：{error}")),
                ..Self::default()
            },
        }
    }

    pub fn status(&self) -> Status {
        Status {
            port: self.preferences.port,
            auto_start: self.preferences.enabled,
            connection: self.server.as_ref().and_then(Server::info),
            error: self.error.clone(),
        }
    }

    pub async fn restore(
        &mut self,
        network: Arc<Shared>,
        open_draft: impl Fn(DesktopDraft) -> Result<(), String> + Send + Sync + 'static,
    ) {
        if self.preferences.enabled {
            match Server::start(network, self.preferences.port.get(), open_draft).await {
                Ok(server) => self.server = Some(server),
                Err(error) => self.error = Some(format!("MCP 自动启动失败：{error}")),
            }
        }
    }

    pub async fn change(
        &mut self,
        data: &Path,
        network: Arc<Shared>,
        port: Option<u16>,
        open_draft: impl Fn(DesktopDraft) -> Result<(), String> + Send + Sync + 'static,
    ) -> Result<Status, String> {
        if let Some(port) = port {
            let port = NonZeroU16::new(port).ok_or("请输入 1 到 65535 之间的端口。")?;
            if let Some(connection) = self.server.as_ref().and_then(Server::info) {
                if connection.port == port.get() {
                    return Ok(self.status());
                }
                return Err("请停止 MCP 服务后再更改端口。".into());
            }
            let server = Server::start(network, port.get(), open_draft).await?;
            if let Err(error) = self.save(
                data,
                Preferences {
                    enabled: true,
                    port,
                },
            ) {
                server.stop().await;
                return Err(error);
            }
            self.server = Some(server);
        } else {
            self.save(
                data,
                Preferences {
                    enabled: false,
                    ..self.preferences
                },
            )?;
            if let Some(server) = self.server.take() {
                server.stop().await;
            }
        }
        self.error = None;
        Ok(self.status())
    }

    fn save(&mut self, data: &Path, preferences: Preferences) -> Result<(), String> {
        let bytes = serde_json::to_vec(&preferences).map_err(|error| error.to_string())?;
        write_data_file(data, FILE, &bytes)
            .map_err(|error| format!("无法保存 MCP 启动设置：{error}"))?;
        self.preferences = preferences;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::loopback;
    use tokio::net::{TcpListener, TcpStream};

    async fn available_port() -> u16 {
        let listener = TcpListener::bind(loopback(0)).await.unwrap();
        listener.local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn restores_the_enabled_port_until_the_service_is_stopped() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path();
        let network = Arc::new(Shared::new(|_, _| {}));
        let mut service = Service::load(data);
        service.restore(network.clone(), |_| Ok(())).await;
        assert!(!service.status().auto_start);
        assert!(service.status().connection.is_none());

        let port = available_port().await;
        let started = service
            .change(data, network.clone(), Some(port), |_| Ok(()))
            .await
            .unwrap();
        let saved = fs::read(data.join(FILE)).unwrap();
        assert_eq!(
            serde_json::from_slice::<serde_json::Value>(&saved).unwrap(),
            serde_json::json!({"enabled": true, "port": port})
        );
        service.server.take().unwrap().stop().await;

        let mut service = Service::load(data);
        service.restore(network.clone(), |_| Ok(())).await;
        let restored = service.status().connection.unwrap();
        assert_eq!(restored.port, port);
        assert_ne!(restored.token, started.connection.unwrap().token);
        assert!(TcpStream::connect(loopback(port)).await.is_ok());

        service
            .change(data, network.clone(), None, |_| Ok(()))
            .await
            .unwrap();
        let mut service = Service::load(data);
        service.restore(network, |_| Ok(())).await;
        assert_eq!(service.status().port.get(), port);
        assert!(!service.status().auto_start);
        assert!(service.status().connection.is_none());
        assert!(TcpStream::connect(loopback(port)).await.is_err());
    }

    #[tokio::test]
    async fn keeps_the_saved_port_when_automatic_start_fails() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path();
        let network = Arc::new(Shared::new(|_, _| {}));
        let listener = TcpListener::bind(loopback(0)).await.unwrap();
        let port = NonZeroU16::new(listener.local_addr().unwrap().port()).unwrap();
        let mut service = Service::default();
        service
            .save(
                data,
                Preferences {
                    enabled: true,
                    port,
                },
            )
            .unwrap();
        let mut service = Service::load(data);
        service.restore(network.clone(), |_| Ok(())).await;
        let status = service.status();
        assert_eq!(status.port, port);
        assert!(status.auto_start);
        assert!(status.connection.is_none());
        assert!(status.error.is_some());

        service
            .change(data, network, None, |_| Ok(()))
            .await
            .unwrap();
        assert!(!Service::load(data).status().auto_start);
    }

    #[tokio::test]
    async fn stops_a_new_listener_if_the_preference_cannot_be_saved() {
        let directory = tempfile::tempdir().unwrap();
        let data = directory.path().join("file-instead-of-directory");
        fs::write(&data, []).unwrap();
        let port = available_port().await;
        let mut service = Service::default();
        let network = Arc::new(Shared::new(|_, _| {}));
        assert!(service
            .change(&data, network, Some(port), |_| Ok(()))
            .await
            .is_err());
        assert!(!service.status().auto_start);
        assert!(service.status().connection.is_none());
        assert!(TcpStream::connect(loopback(port)).await.is_err());
    }
}
