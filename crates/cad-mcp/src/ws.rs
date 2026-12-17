use std::collections::{BTreeMap, HashMap};
use std::sync::Arc;

use axum::extract::ws::{Message, WebSocket, WebSocketUpgrade};
use axum::extract::State;
use axum::response::Response;
use cad_doc::{
    DocCommand, DocEvent, DocQuery, DocRegistry, EvaluatedBody, EvaluatedDocSnapshot, ParamDef,
    ParamTable, ParamUnit, QueryResult, TopoInspectItem, TreeSummaryFeature,
};
use cad_types::{DocError, DocId, FeatureId, GeomSignature, PartId, TopoKind, TopoRef, TopoRole};
use futures_util::stream::SplitSink;
use futures_util::{SinkExt, StreamExt};
use tokio::sync::broadcast;

use crate::tools::doc_error_code;
use crate::ws_protocol::{encode_mesh_frame, WsClientMessage, WsServerMessage};

/// Axum HTTP upgrade handler mounting the live `/ws` viewport synchronization channel.
pub async fn ws_upgrade_handler(
    ws: WebSocketUpgrade,
    State(registry): State<Arc<DocRegistry>>,
) -> Response {
    ws.on_upgrade(move |socket| handle_ws_connection(socket, registry))
}

/// Resolves the active topological selection in `snap` into [`TopoInspectItem`] descriptors
/// by matching against the primary body first and then any remaining evaluated bodies.
pub fn build_selection_items(snap: &EvaluatedDocSnapshot) -> Vec<TopoInspectItem> {
    build_selection_items_with_bodies(snap).0
}

/// Resolves the active topological selection in `snap` into parallel `(items, bodies)` vectors
/// by matching against the primary body first and then any remaining evaluated bodies.
pub fn build_selection_items_with_bodies(
    snap: &EvaluatedDocSnapshot,
) -> (Vec<TopoInspectItem>, Vec<String>) {
    if snap.active_selection.is_empty() {
        return (Vec::new(), Vec::new());
    }

    let primary_name = snap.evaluated.primary_body.as_deref();
    let mut ordered_bodies: Vec<(&str, &EvaluatedBody)> =
        Vec::with_capacity(snap.evaluated.bodies.len());
    if let Some((name, primary)) =
        primary_name.and_then(|name| snap.evaluated.bodies.get(name).map(|body| (name, body)))
    {
        ordered_bodies.push((name, primary));
    }
    for (name, body) in &snap.evaluated.bodies {
        if Some(name.as_str()) != primary_name {
            ordered_bodies.push((name.as_str(), body));
        }
    }

    let part_id = &snap.project.part.part_id;
    let mut items = Vec::with_capacity(snap.active_selection.len());
    let mut bodies = Vec::with_capacity(snap.active_selection.len());
    for sel in &snap.active_selection {
        if let Some((item, body_name)) =
            find_topo_item_across_bodies(part_id, &ordered_bodies, sel, false)
                .or_else(|| find_topo_item_across_bodies(part_id, &ordered_bodies, sel, true))
        {
            items.push(item);
            bodies.push(body_name);
        }
    }
    (items, bodies)
}

fn build_selection_state_message(snap: &EvaluatedDocSnapshot) -> WsServerMessage {
    let (items, bodies) = build_selection_items_with_bodies(snap);
    WsServerMessage::SelectionState {
        doc_id: snap.doc_id.0.clone(),
        items,
        bodies,
    }
}

fn find_topo_item_across_bodies(
    part_id: &PartId,
    bodies: &[(&str, &EvaluatedBody)],
    target: &TopoRef,
    hash_fallback: bool,
) -> Option<(TopoInspectItem, String)> {
    if &target.part_id != part_id {
        return None;
    }
    let kind_hint = infer_target_kind(target);
    if kind_hint == Some(TopoKind::Vertex) {
        return None;
    }

    for &(body_name, body) in bodies {
        if kind_hint != Some(TopoKind::Edge) {
            if let Some(item) =
                find_matching_topo_entry(body.topo_map.all_faces(part_id), target, hash_fallback)
            {
                return Some((item, body_name.to_string()));
            }
        }
        if kind_hint != Some(TopoKind::Face) {
            if let Some(item) =
                find_matching_topo_entry(body.topo_map.all_edges(part_id), target, hash_fallback)
            {
                return Some((item, body_name.to_string()));
            }
        }
    }
    None
}

fn infer_target_kind(target: &TopoRef) -> Option<TopoKind> {
    if let Some(ref hint) = target.fallback_hint {
        return Some(hint.kind);
    }
    match target.stable_id.role {
        TopoRole::DerivedEdge { .. } | TopoRole::BoundaryEdge { .. } => Some(TopoKind::Edge),
        TopoRole::Imported(_) => None,
        _ => Some(TopoKind::Face),
    }
}

fn find_matching_topo_entry(
    entries: Vec<(u32, TopoRef, GeomSignature)>,
    target: &TopoRef,
    hash_fallback: bool,
) -> Option<TopoInspectItem> {
    let target_hash = target.stable_id.stable_hash();
    entries
        .into_iter()
        .find(|(_, topo_ref, _)| {
            if hash_fallback {
                topo_ref.stable_id.stable_hash() == target_hash
            } else {
                topo_ref.stable_id == target.stable_id
            }
        })
        .map(|(index, topo_ref, signature)| TopoInspectItem {
            index,
            short_label: topo_ref.stable_id.short_label(),
            topo_ref,
            signature,
        })
}

struct SyncData {
    snap: Arc<EvaluatedDocSnapshot>,
    doc_name: String,
    rollback_cursor: Option<FeatureId>,
    params: ParamTable,
    features: Vec<TreeSummaryFeature>,
    bodies: Vec<String>,
}

struct WsSession {
    registry: Arc<DocRegistry>,
    ws_tx: SplitSink<WebSocket, Message>,
    subscribed_doc: Option<DocId>,
    last_synced_version: Option<u64>,
    last_broadcast_versions: HashMap<DocId, u64>,
}

impl WsSession {
    fn new(registry: Arc<DocRegistry>, ws_tx: SplitSink<WebSocket, Message>) -> Self {
        Self {
            registry,
            ws_tx,
            subscribed_doc: None,
            last_synced_version: None,
            last_broadcast_versions: HashMap::new(),
        }
    }

    async fn send_json(&mut self, msg: &WsServerMessage) -> Result<(), ()> {
        let text = match serde_json::to_string(msg) {
            Ok(s) => s,
            Err(err) => {
                tracing::error!(error = %err, "failed to serialize WsServerMessage");
                return Err(());
            }
        };
        self.ws_tx
            .send(Message::Text(text.into()))
            .await
            .map_err(|_| ())
    }

    async fn send_binary(&mut self, bytes: Vec<u8>) -> Result<(), ()> {
        self.ws_tx
            .send(Message::Binary(bytes.into()))
            .await
            .map_err(|_| ())
    }

    async fn send_error(&mut self, code: &str, message: impl Into<String>) -> Result<(), ()> {
        self.send_json(&WsServerMessage::Error {
            code: code.to_string(),
            message: message.into(),
        })
        .await
    }

    async fn send_doc_error(&mut self, err: &DocError) -> Result<(), ()> {
        self.send_error(doc_error_code(err), err.to_string()).await
    }

    async fn send_docs_list(&mut self) -> Result<(), ()> {
        let docs = self.registry.list_docs();
        self.last_broadcast_versions.clear();
        for doc in &docs {
            self.last_broadcast_versions
                .insert(doc.doc_id.clone(), doc.version);
        }
        self.send_json(&WsServerMessage::DocsList { docs }).await
    }

    async fn fetch_sync_data(&self, doc_id: &DocId) -> Result<SyncData, DocError> {
        for attempt in 0..16 {
            let snap = self.registry.snapshot(doc_id).await?;
            let tree = self.registry.query(doc_id, DocQuery::InspectTree).await?;
            let QueryResult::Tree {
                version: tree_version,
                features,
                ..
            } = tree
            else {
                return Err(DocError::InvalidInput(
                    "unexpected query result for InspectTree".to_string(),
                ));
            };

            if tree_version == snap.version || attempt == 15 {
                let doc_name = snap.project.doc_name.clone();
                let rollback_cursor = snap.project.part.rollback_cursor.clone();
                let params = snap.project.params.clone();
                let bodies = snap.evaluated.bodies.keys().cloned().collect();
                return Ok(SyncData {
                    snap,
                    doc_name,
                    rollback_cursor,
                    params,
                    features,
                    bodies,
                });
            }
        }
        unreachable!("loop returns on attempt == 15")
    }

    async fn push_doc_sync(
        &mut self,
        doc_id: &DocId,
        body_filter: Option<&[String]>,
        removed_bodies: Vec<String>,
        expected_version: Option<u64>,
    ) -> Result<Result<(), DocError>, ()> {
        let data = match self.fetch_sync_data(doc_id).await {
            Ok(d) => d,
            Err(err) => return Ok(Err(err)),
        };

        let version_matches = expected_version.is_none_or(|ev| data.snap.version == ev);
        let effective_filter = if version_matches { body_filter } else { None };

        let mut binary_frames = Vec::new();
        match effective_filter {
            None => {
                for (body_name, eval_body) in &data.snap.evaluated.bodies {
                    match encode_mesh_frame(
                        &data.snap.doc_id.0,
                        body_name,
                        data.snap.version,
                        &eval_body.mesh,
                    ) {
                        Ok(frame) => binary_frames.push(frame),
                        Err(msg) => return Ok(Err(DocError::InvalidInput(msg))),
                    }
                }
            }
            Some(dirty_bodies) => {
                for body_name in dirty_bodies {
                    if let Some(eval_body) = data.snap.evaluated.bodies.get(body_name) {
                        match encode_mesh_frame(
                            &data.snap.doc_id.0,
                            body_name,
                            data.snap.version,
                            &eval_body.mesh,
                        ) {
                            Ok(frame) => binary_frames.push(frame),
                            Err(msg) => return Ok(Err(DocError::InvalidInput(msg))),
                        }
                    }
                }
            }
        }

        let clean_removed: Vec<String> = removed_bodies
            .into_iter()
            .filter(|name| !data.snap.evaluated.bodies.contains_key(name))
            .collect();

        let doc_state = WsServerMessage::DocState {
            doc_id: data.snap.doc_id.0.clone(),
            doc_name: data.doc_name,
            version: data.snap.version,
            rollback_cursor: data.rollback_cursor,
            params: data.params,
            features: data.features,
            bodies: data.bodies,
            removed_bodies: clean_removed,
        };
        self.send_json(&doc_state).await?;

        for frame in binary_frames {
            self.send_binary(frame).await?;
        }

        let selection = build_selection_state_message(&data.snap);
        self.send_json(&selection).await?;

        self.last_synced_version = Some(data.snap.version);
        Ok(Ok(()))
    }

    async fn execute_client_command(&mut self, doc_id: DocId, cmd: DocCommand) -> Result<(), ()> {
        if let Err(err) = self.registry.execute(&doc_id, cmd).await {
            self.send_doc_error(&err).await?;
        }
        Ok(())
    }

    async fn handle_client_message(&mut self, raw_text: &str) -> Result<(), ()> {
        let msg: WsClientMessage = match serde_json::from_str(raw_text) {
            Ok(parsed) => parsed,
            Err(err) => {
                return self
                    .send_error("InvalidInput", format!("invalid WebSocket message: {err}"))
                    .await;
            }
        };

        match msg {
            WsClientMessage::ListDocs => self.send_docs_list().await,
            WsClientMessage::Subscribe { doc_id } => {
                let target = DocId(doc_id);
                self.subscribed_doc = Some(target.clone());
                self.last_synced_version = None;
                match self.push_doc_sync(&target, None, Vec::new(), None).await? {
                    Ok(()) => Ok(()),
                    Err(err) => {
                        self.subscribed_doc = None;
                        self.last_synced_version = None;
                        self.send_doc_error(&err).await
                    }
                }
            }
            WsClientMessage::Unsubscribe => {
                self.subscribed_doc = None;
                self.last_synced_version = None;
                Ok(())
            }
            WsClientMessage::Pick {
                doc_id,
                body,
                kind,
                index,
                append: _,
                hover: true,
            } => {
                let target = DocId(doc_id);
                match self
                    .registry
                    .query(&target, DocQuery::PickTopo { body, kind, index })
                    .await
                {
                    Ok(QueryResult::Pick { body, item }) => {
                        self.send_json(&WsServerMessage::HoverInfo {
                            doc_id: target.0,
                            body,
                            item,
                        })
                        .await
                    }
                    Ok(_) => {
                        self.send_error("InvalidInput", "unexpected query result for PickTopo")
                            .await
                    }
                    Err(err) => self.send_doc_error(&err).await,
                }
            }
            WsClientMessage::Pick {
                doc_id,
                body,
                kind,
                index,
                append,
                hover: false,
            } => {
                self.execute_client_command(
                    DocId(doc_id),
                    DocCommand::PickAndSelect {
                        body,
                        kind,
                        index,
                        append,
                    },
                )
                .await
            }
            WsClientMessage::ClearSelection { doc_id } => {
                self.execute_client_command(
                    DocId(doc_id),
                    DocCommand::SetSelection {
                        selection: Vec::new(),
                    },
                )
                .await
            }
            WsClientMessage::SetParam {
                doc_id,
                name,
                expression,
            } => {
                let target = DocId(doc_id);
                match self.registry.snapshot(&target).await {
                    Ok(snap) => {
                        let unit = snap
                            .project
                            .params
                            .params
                            .get(&name)
                            .map(|p| p.unit)
                            .unwrap_or(ParamUnit::Millimeter);
                        let mut params = BTreeMap::new();
                        params.insert(name, ParamDef { expression, unit });
                        self.execute_client_command(target, DocCommand::SetParams { params })
                            .await
                    }
                    Err(err) => self.send_doc_error(&err).await,
                }
            }
            WsClientMessage::SetRollback { doc_id, cursor } => {
                self.execute_client_command(
                    DocId(doc_id),
                    DocCommand::SetRollback {
                        cursor: cursor.map(FeatureId),
                    },
                )
                .await
            }
            WsClientMessage::SuppressFeature {
                doc_id,
                feature_id,
                suppressed,
            } => {
                self.execute_client_command(
                    DocId(doc_id),
                    DocCommand::SuppressFeature {
                        id: FeatureId(feature_id),
                        suppressed,
                    },
                )
                .await
            }
            WsClientMessage::Undo { doc_id } => {
                self.execute_client_command(DocId(doc_id), DocCommand::Undo)
                    .await
            }
            WsClientMessage::Redo { doc_id } => {
                self.execute_client_command(DocId(doc_id), DocCommand::Redo)
                    .await
            }
        }
    }

    async fn handle_subscribed_doc_err(&mut self, err: DocError) -> Result<(), ()> {
        match err {
            DocError::DocNotFound(_) => {
                self.subscribed_doc = None;
                self.last_synced_version = None;
                Ok(())
            }
            other => self.send_doc_error(&other).await,
        }
    }

    async fn handle_doc_event(&mut self, event: DocEvent) -> Result<(), ()> {
        match event {
            DocEvent::DocCreated { .. } | DocEvent::DocOpened { .. } => self.send_docs_list().await,
            DocEvent::DocClosed { doc_id } => {
                if self.subscribed_doc.as_ref() == Some(&doc_id) {
                    self.subscribed_doc = None;
                    self.last_synced_version = None;
                }
                self.send_docs_list().await
            }
            DocEvent::DocUpdated {
                doc_id,
                version,
                dirty_bodies,
                removed_bodies,
            } => {
                let needs_docs_list = self
                    .last_broadcast_versions
                    .get(&doc_id)
                    .is_none_or(|&prev_ver| version > prev_ver);
                if needs_docs_list {
                    self.send_docs_list().await?;
                }

                if self.subscribed_doc.as_ref() == Some(&doc_id)
                    && self.last_synced_version.is_none_or(|v| version > v)
                {
                    if let Err(err) = self
                        .push_doc_sync(&doc_id, Some(&dirty_bodies), removed_bodies, Some(version))
                        .await?
                    {
                        self.handle_subscribed_doc_err(err).await?;
                    }
                }
                Ok(())
            }
            DocEvent::SelectionChanged { doc_id, .. } => {
                if self.subscribed_doc.as_ref() == Some(&doc_id) {
                    match self.registry.snapshot(&doc_id).await {
                        Ok(snap) => {
                            let msg = build_selection_state_message(&snap);
                            self.send_json(&msg).await?;
                        }
                        Err(err) => self.handle_subscribed_doc_err(err).await?,
                    }
                }
                Ok(())
            }
        }
    }

    async fn handle_lagged(&mut self) -> Result<(), ()> {
        self.send_docs_list().await?;
        if let Some(doc_id) = self.subscribed_doc.clone() {
            if let Err(err) = self.push_doc_sync(&doc_id, None, Vec::new(), None).await? {
                self.handle_subscribed_doc_err(err).await?;
            }
        }
        Ok(())
    }
}

async fn handle_ws_connection(socket: WebSocket, registry: Arc<DocRegistry>) {
    let mut event_rx = registry.subscribe_events();
    let (ws_tx, mut ws_rx) = socket.split();
    let mut session = WsSession::new(registry, ws_tx);

    if session.send_docs_list().await.is_err() {
        return;
    }

    loop {
        tokio::select! {
            ws_msg = ws_rx.next() => {
                match ws_msg {
                    Some(Ok(Message::Text(txt))) => {
                        if session.handle_client_message(txt.as_ref()).await.is_err() {
                            break;
                        }
                    }
                    Some(Ok(Message::Binary(_))) => {
                        if session
                            .send_error("InvalidInput", "binary WebSocket messages from client are not supported")
                            .await
                            .is_err()
                        {
                            break;
                        }
                    }
                    Some(Ok(Message::Ping(_) | Message::Pong(_))) => {}
                    Some(Ok(Message::Close(_))) | None | Some(Err(_)) => break,
                }
            }
            event_res = event_rx.recv() => {
                match event_res {
                    Ok(event) => {
                        if session.handle_doc_event(event).await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Lagged(skipped)) => {
                        tracing::warn!(skipped, "WebSocket client lagged behind DocRegistry events; resyncing");
                        if session.handle_lagged().await.is_err() {
                            break;
                        }
                    }
                    Err(broadcast::error::RecvError::Closed) => break,
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use std::net::SocketAddr;
    use std::time::Duration;

    use cad_doc::{
        DimValue, ExprOrVal, ExtrudeOp, FeatureKind, FeatureNode, PlaneRef, SketchDoc, SketchMacro,
        SketchSupport,
    };
    use cad_render::HeadlessRenderer;
    use tokio::time::timeout;
    use tokio_tungstenite::connect_async;
    use tokio_tungstenite::tungstenite::Message as ClientWsMsg;

    use super::*;
    use crate::serve_http;

    #[tokio::test]
    async fn set_param_preserves_unit_and_build_selection_handles_secondary_body() {
        let registry = Arc::new(DocRegistry::new());
        let renderer = Arc::new(HeadlessRenderer::new().expect("renderer"));
        let doc_id = DocId("ws-unit-doc".to_string());
        registry
            .create_doc(Some(doc_id.clone()), Some("UnitWs".to_string()))
            .await
            .unwrap();

        let mut params = BTreeMap::new();
        params.insert(
            "tilt".to_string(),
            ParamDef {
                expression: "30".to_string(),
                unit: ParamUnit::Degree,
            },
        );
        let mut sk1 = SketchDoc::default();
        sk1.expand_macro(&SketchMacro::RectangleCenter {
            cx: 0.0,
            cy: 0.0,
            width: DimValue::Literal(10.0),
            height: DimValue::Literal(10.0),
            construction: false,
        });
        let mut sk2 = SketchDoc::default();
        sk2.expand_macro(&SketchMacro::RectangleCenter {
            cx: 50.0,
            cy: 0.0,
            width: DimValue::Literal(8.0),
            height: DimValue::Literal(8.0),
            construction: false,
        });

        registry
            .execute_tx(
                &doc_id,
                vec![
                    DocCommand::SetParams { params },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("sk1".to_string()),
                            name: "Sk1".to_string(),
                            kind: FeatureKind::Sketch {
                                support: SketchSupport::Plane(PlaneRef::StandardXY),
                                doc: sk1,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("ex1".to_string()),
                            name: "Ex1".to_string(),
                            kind: FeatureKind::Extrude {
                                sketch_id: FeatureId("sk1".to_string()),
                                profile_id: None,
                                depth: ExprOrVal::Value(10.0),
                                operation: ExtrudeOp::NewBody,
                                symmetric: false,
                                flip_direction: false,
                                target_body: None,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("sk2".to_string()),
                            name: "Sk2".to_string(),
                            kind: FeatureKind::Sketch {
                                support: SketchSupport::Plane(PlaneRef::StandardXY),
                                doc: sk2,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("ex2".to_string()),
                            name: "Ex2".to_string(),
                            kind: FeatureKind::Extrude {
                                sketch_id: FeatureId("sk2".to_string()),
                                profile_id: None,
                                depth: ExprOrVal::Value(6.0),
                                operation: ExtrudeOp::NewBody,
                                symmetric: false,
                                flip_direction: false,
                                target_body: None,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::PickAndSelect {
                        body: Some("body_1".to_string()),
                        kind: TopoKind::Face,
                        index: 0,
                        append: false,
                    },
                ],
            )
            .await
            .unwrap();

        let snap = registry.snapshot(&doc_id).await.unwrap();
        let items = build_selection_items(&snap);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].index, 0);

        let (addr, shutdown_tx) = serve_http(
            SocketAddr::from(([127, 0, 0, 1], 0)),
            Arc::clone(&registry),
            renderer,
        )
        .await
        .unwrap();

        let (mut ws, _) = connect_async(format!("ws://{addr}/ws")).await.unwrap();
        let _ = ws.next().await; // initial DocsList

        // Malformed JSON yields Error(InvalidInput) without closing socket
        ws.send(ClientWsMsg::text("{not-json")).await.unwrap();
        let err_frame = timeout(Duration::from_secs(2), ws.next())
            .await
            .unwrap()
            .unwrap()
            .unwrap();
        let err_msg: WsServerMessage = serde_json::from_str(err_frame.to_text().unwrap()).unwrap();
        assert!(
            matches!(err_msg, WsServerMessage::Error { ref code, .. } if code == "InvalidInput")
        );

        // SetParam preserves Degree unit on "tilt" and defaults new param "offset" to Millimeter
        let set_tilt = serde_json::to_string(&WsClientMessage::SetParam {
            doc_id: doc_id.0.clone(),
            name: "tilt".to_string(),
            expression: "45".to_string(),
        })
        .unwrap();
        ws.send(ClientWsMsg::text(set_tilt)).await.unwrap();
        let _ = timeout(Duration::from_secs(2), ws.next()).await;

        let set_offset = serde_json::to_string(&WsClientMessage::SetParam {
            doc_id: doc_id.0.clone(),
            name: "offset".to_string(),
            expression: "12".to_string(),
        })
        .unwrap();
        ws.send(ClientWsMsg::text(set_offset)).await.unwrap();
        let _ = timeout(Duration::from_secs(2), ws.next()).await;

        let updated = registry.snapshot(&doc_id).await.unwrap();
        let tilt = updated.project.params.params.get("tilt").unwrap();
        assert_eq!(tilt.expression, "45");
        assert_eq!(tilt.unit, ParamUnit::Degree);
        let offset = updated.project.params.params.get("offset").unwrap();
        assert_eq!(offset.expression, "12");
        assert_eq!(offset.unit, ParamUnit::Millimeter);

        let _ = shutdown_tx.send(());
    }

    #[tokio::test]
    async fn build_selection_items_with_bodies_attributes_multi_body_selection() {
        let registry = Arc::new(DocRegistry::new());
        let doc_id = DocId("ws-multibody-sel".to_string());
        registry
            .create_doc(Some(doc_id.clone()), Some("MultiBody".to_string()))
            .await
            .unwrap();

        let mut sk1 = SketchDoc::default();
        sk1.expand_macro(&SketchMacro::RectangleCenter {
            cx: 0.0,
            cy: 0.0,
            width: DimValue::Literal(10.0),
            height: DimValue::Literal(10.0),
            construction: false,
        });
        let mut sk2 = SketchDoc::default();
        sk2.expand_macro(&SketchMacro::RectangleCenter {
            cx: 50.0,
            cy: 0.0,
            width: DimValue::Literal(8.0),
            height: DimValue::Literal(8.0),
            construction: false,
        });

        registry
            .execute_tx(
                &doc_id,
                vec![
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("sk1".to_string()),
                            name: "Sk1".to_string(),
                            kind: FeatureKind::Sketch {
                                support: SketchSupport::Plane(PlaneRef::StandardXY),
                                doc: sk1,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("ex1".to_string()),
                            name: "Ex1".to_string(),
                            kind: FeatureKind::Extrude {
                                sketch_id: FeatureId("sk1".to_string()),
                                profile_id: None,
                                depth: ExprOrVal::Value(10.0),
                                operation: ExtrudeOp::NewBody,
                                symmetric: false,
                                flip_direction: false,
                                target_body: None,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("sk2".to_string()),
                            name: "Sk2".to_string(),
                            kind: FeatureKind::Sketch {
                                support: SketchSupport::Plane(PlaneRef::StandardXY),
                                doc: sk2,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::AddFeature {
                        node: FeatureNode {
                            id: FeatureId("ex2".to_string()),
                            name: "Ex2".to_string(),
                            kind: FeatureKind::Extrude {
                                sketch_id: FeatureId("sk2".to_string()),
                                profile_id: None,
                                depth: ExprOrVal::Value(6.0),
                                operation: ExtrudeOp::NewBody,
                                symmetric: false,
                                flip_direction: false,
                                target_body: None,
                            },
                            suppressed: false,
                        },
                        after: None,
                    },
                    DocCommand::PickAndSelect {
                        body: Some("body_1".to_string()),
                        kind: TopoKind::Face,
                        index: 1,
                        append: false,
                    },
                    DocCommand::PickAndSelect {
                        body: Some("body_0".to_string()),
                        kind: TopoKind::Edge,
                        index: 2,
                        append: true,
                    },
                ],
            )
            .await
            .unwrap();

        let snap = registry.snapshot(&doc_id).await.unwrap();
        let (items, bodies) = build_selection_items_with_bodies(&snap);
        assert_eq!(items.len(), 2);
        assert_eq!(items[0].index, 1);
        assert_eq!(items[0].signature.kind, TopoKind::Face);
        assert_eq!(items[1].index, 2);
        assert_eq!(items[1].signature.kind, TopoKind::Edge);
        assert_eq!(bodies, vec!["body_1".to_string(), "body_0".to_string()]);
        assert_eq!(build_selection_items(&snap), items);
    }
}
