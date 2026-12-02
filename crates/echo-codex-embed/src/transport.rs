use codex_app_server_client::{InProcessAppServerRequestHandle, InProcessServerEvent};
use codex_app_server_protocol::{ClientNotification, ClientRequest, RequestId};
use echo_codex::{
    codex_io::{LocalFuture, LocalProgress, LocalTransport},
    codex_protocol::{Message, decode_value},
    codex_rpc::RpcError,
};
use futures_util::{StreamExt, stream::FuturesUnordered};
use serde_json::{Value, json};
use std::{future::pending, time::Duration};
use tokio::{
    sync::{mpsc, watch},
    time::timeout,
};

pub(crate) struct Transport {
    client: InProcessAppServerRequestHandle,
    events: mpsc::Receiver<InProcessServerEvent>,
    retired: watch::Receiver<Option<RpcError>>,
    requests: FuturesUnordered<LocalFuture<'static, LocalProgress>>,
    acknowledgement: Option<LocalFuture<'static, ()>>,
    limit: usize,
    deadline: Duration,
}

impl Transport {
    pub(crate) fn new(
        client: InProcessAppServerRequestHandle,
        events: mpsc::Receiver<InProcessServerEvent>,
        retired: watch::Receiver<Option<RpcError>>,
        limit: usize,
        deadline: Duration,
    ) -> Self {
        Self {
            client,
            events,
            retired,
            requests: FuturesUnordered::new(),
            acknowledgement: None,
            limit,
            deadline,
        }
    }

    async fn next(&mut self, outgoing: Option<&Value>) -> Result<LocalProgress, RpcError> {
        if let Some(reason) = *self.retired.borrow() {
            return Err(reason);
        }
        if let Some(value) = outgoing
            && self.acknowledgement.is_none()
            && self.requests.len() < self.limit
            && self.submit(value)?
        {
            return Ok(LocalProgress::Sent);
        }
        tokio::select! {
            biased;
            _ = self.retired.changed() => Err(self.retired.borrow().unwrap_or(RpcError::Disconnected)),
            result = acknowledge(&mut self.acknowledgement) => {
                self.acknowledgement.take();
                result.map(|()| LocalProgress::Sent)
            },
            result = self.requests.next(), if !self.requests.is_empty() => {
                result.ok_or(RpcError::Disconnected)?
            },
            event = self.events.recv() => event
                .ok_or(RpcError::Disconnected)
                .and_then(project_event)
                .map(LocalProgress::Received),
        }
    }

    fn submit(&mut self, value: &Value) -> Result<bool, RpcError> {
        let client = self.client.clone();
        if value.get("method").is_some() && value.get("id").is_some() {
            let request = serde_json::from_value(value.clone()).map_err(|_| RpcError::Malformed)?;
            self.requests.push(Box::pin(call(client, request, self.deadline)));
            return Ok(true);
        }
        self.acknowledgement = Some(if let Some(result) = value.get("result") {
            let id: RequestId = serde_json::from_value(value["id"].clone()).map_err(|_| RpcError::Malformed)?;
            let result = result.clone();
            Box::pin(async move {
                client
                    .resolve_server_request(id, result)
                    .await
                    .map_err(|_| RpcError::Disconnected)
            })
        } else {
            let notification: ClientNotification =
                serde_json::from_value(value.clone()).map_err(|_| RpcError::Malformed)?;
            Box::pin(async move { client.notify(notification).await.map_err(|_| RpcError::Disconnected) })
        });
        Ok(false)
    }
}

impl LocalTransport for Transport {
    fn step<'a>(&'a mut self, outgoing: Option<&'a Value>) -> LocalFuture<'a, LocalProgress> {
        Box::pin(self.next(outgoing))
    }
}

async fn acknowledge(ack: &mut Option<LocalFuture<'static, ()>>) -> Result<(), RpcError> {
    match ack {
        Some(ack) => ack.await,
        None => pending().await,
    }
}

async fn call(
    client: InProcessAppServerRequestHandle,
    request: ClientRequest,
    deadline: Duration,
) -> Result<LocalProgress, RpcError> {
    let id = request.id().clone();
    match timeout(deadline, client.request(request)).await {
        Ok(Ok(Ok(result))) => decode_value(json!({"id": id, "result": result})),
        Ok(Ok(Err(error))) => decode_value(json!({"id": id, "error": error})),
        Ok(Err(_)) => Err(RpcError::Disconnected),
        // The shared RPC state already tracks the earlier per-request deadline.
        // A late result is discarded there without disconnecting other requests.
        Err(_) => return Ok(LocalProgress::Wake),
    }
    .map(LocalProgress::Received)
}

fn project_event(event: InProcessServerEvent) -> Result<Message, RpcError> {
    let value = match event {
        InProcessServerEvent::ServerRequest(request) => serde_json::to_value(request),
        InProcessServerEvent::ServerNotification(note) => serde_json::to_value(note),
        InProcessServerEvent::Lagged { .. } => return Err(RpcError::EventsFull),
    }
    .map_err(|_| RpcError::Malformed)?;
    decode_value(value)
}
