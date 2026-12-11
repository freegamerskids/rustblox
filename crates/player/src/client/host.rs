//! The client view the window runner drives.
//!
//! `player play` presents one client: either client 1 of an in-process
//! [`Session`] or a joined [`LiveClient`]. [`PlayHost`] is the seam between the
//! winit window and that view. It owns the per-frame advance, the queued input,
//! the logical client size and GUI inset, a health check and the output drain;
//! the window itself never reaches into a session or a live replica directly.
//!
//! Both implementations are plain library values, so the frame path that uses
//! them (`crate::client::frame`) runs headless in tests: no window, GPU or
//! display is needed to advance a live replica and build its render input and
//! GUI draw list.

use rbx_math::Vector2;
use rbx_script::OutputKind;
use rbx_variant::Variant;

use super::runner::PlayError;
use crate::engine::live::LiveClient;
use crate::engine::{Engine, Session};

/// The fresh host output captured since the previous drain, already formatted
/// for its stream.
///
/// Each entry is one line without its trailing newline. An uncaught error with
/// a stack trace contributes the `error: …` line and then one entry holding
/// the trace text.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct HostOutput {
    /// Lines for standard output.
    pub stdout: Vec<String>,
    /// Lines for standard error.
    pub stderr: Vec<String>,
}

/// One client view the window runner can display and drive.
///
/// The runner calls [`Self::push_input`] before [`Self::advance`]; the input
/// batch is then dispatched at the client input row of the advanced frame.
/// [`Self::set_client_size`] runs on window creation and on every resize and
/// owns both the input layout size and the script-visible `Camera.ViewportSize`
/// write.
pub trait PlayHost {
    /// The script host over the displayed replica.
    fn engine(&self) -> &Engine;

    /// Mutable access to the displayed script host.
    fn engine_mut(&mut self) -> &mut Engine;

    /// Queues normalized host input for the displayed client's next frame.
    fn push_input(&mut self, events: Vec<rbx_input::HostEvent>);

    /// Sets the logical client-area size for input and the current camera.
    fn set_client_size(&mut self, size: Vector2) -> Result<(), PlayError>;

    /// Sets the top-left GUI inset used by input coordinate conversion.
    fn set_gui_inset(&mut self, inset: Vector2);

    /// Advances one scheduler frame by `delta` seconds.
    fn advance(&mut self, delta: f64);

    /// Checks that the view can keep running.
    ///
    /// A local session is always healthy. A live client reports a closed
    /// transport here so the window closes instead of presenting a replica
    /// that can no longer update.
    fn health(&mut self) -> Result<(), PlayError>;

    /// Takes the fresh output, error and network records.
    fn drain_output(&mut self) -> HostOutput;
}

/// Client 1 of an in-process [`Session`].
///
/// The server and every client advance in connection order, as
/// [`Session::advance`] does; the window host drives the engines itself only so
/// it can pass the measured real-time delta.
pub struct SessionClientView {
    session: Session,
}

impl SessionClientView {
    /// Wraps an already-built session.
    pub fn new(session: Session) -> Self {
        Self { session }
    }

    /// The session this view drives.
    pub fn session(&self) -> &Session {
        &self.session
    }

    /// Mutable access to the session this view drives.
    pub fn session_mut(&mut self) -> &mut Session {
        &mut self.session
    }

    /// Client 1's script host.
    ///
    /// The session constructor requires at least one client, so this never
    /// returns `None` through a value built by [`SessionClientView::new`].
    fn displayed(&self) -> &Engine {
        self.session
            .client(0)
            .expect("a session view always has a client 1")
    }

    fn displayed_mut(&mut self) -> &mut Engine {
        self.session
            .client_mut(0)
            .expect("a session view always has a client 1")
    }
}

impl std::fmt::Debug for SessionClientView {
    fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        formatter
            .debug_struct("SessionClientView")
            .field("session", &self.session)
            .finish()
    }
}

impl PlayHost for SessionClientView {
    fn engine(&self) -> &Engine {
        self.displayed()
    }

    fn engine_mut(&mut self) -> &mut Engine {
        self.displayed_mut()
    }

    fn push_input(&mut self, events: Vec<rbx_input::HostEvent>) {
        self.displayed_mut().push_input(events);
    }

    fn set_client_size(&mut self, size: Vector2) -> Result<(), PlayError> {
        self.displayed_mut().set_client_size(size);
        write_camera_viewport(self.displayed(), size)
    }

    fn set_gui_inset(&mut self, inset: Vector2) {
        self.displayed_mut().set_gui_inset(inset);
    }

    fn advance(&mut self, delta: f64) {
        self.session.server_mut().advance(delta);
        if let Some(client) = self.session.client_mut(0) {
            client.advance(delta);
        }
        for index in 1..self.session.client_count() {
            if let Some(client) = self.session.client_mut(index) {
                client.advance(delta);
            }
        }
    }

    fn health(&mut self) -> Result<(), PlayError> {
        Ok(())
    }

    fn drain_output(&mut self) -> HostOutput {
        let mut output = HostOutput::default();
        for record in &self.session.take_outputs() {
            match record.kind {
                OutputKind::Print => {
                    output
                        .stdout
                        .push(format!("[{}] {}", record.context, record.text));
                }
                OutputKind::Warn => {
                    output
                        .stderr
                        .push(format!("warning: [{}] {}", record.context, record.text));
                }
            }
        }
        for record in &self.session.take_errors() {
            output.stderr.push(format!(
                "error: [{}] {}",
                record.context, record.record.message
            ));
            let trace = record.record.trace.trim_end();
            if !trace.is_empty() {
                output.stderr.push(trace.to_owned());
            }
        }
        for (context, error) in &self.session.take_network_errors() {
            output
                .stderr
                .push(format!("warning: [{context}] network: {error}"));
        }
        output
    }
}

impl PlayHost for LiveClient {
    fn engine(&self) -> &Engine {
        LiveClient::engine(self)
    }

    fn engine_mut(&mut self) -> &mut Engine {
        LiveClient::engine_mut(self)
    }

    fn push_input(&mut self, events: Vec<rbx_input::HostEvent>) {
        self.engine_mut().push_input(events);
    }

    fn set_client_size(&mut self, size: Vector2) -> Result<(), PlayError> {
        self.engine_mut().set_client_size(size);
        write_camera_viewport(self.engine(), size)
    }

    fn set_gui_inset(&mut self, inset: Vector2) {
        self.engine_mut().set_gui_inset(inset);
    }

    fn advance(&mut self, delta: f64) {
        LiveClient::advance(self, delta);
    }

    fn health(&mut self) -> Result<(), PlayError> {
        if self.is_connected() {
            Ok(())
        } else {
            Err(PlayError::LiveClosed)
        }
    }

    fn drain_output(&mut self) -> HostOutput {
        let mut output = HostOutput::default();
        for record in self.take_output() {
            match record.kind {
                OutputKind::Print => output.stdout.push(format!("[client1] {}", record.text)),
                OutputKind::Warn => output
                    .stderr
                    .push(format!("warning: [client1] {}", record.text)),
            }
        }
        for record in self.take_errors() {
            output
                .stderr
                .push(format!("error: [client1] {}", record.message));
            let trace = record.trace.trim_end();
            if !trace.is_empty() {
                output.stderr.push(trace.to_owned());
            }
        }
        for error in self.take_network_errors() {
            output
                .stderr
                .push(format!("warning: [client1] network: {error}"));
        }
        output
    }
}

/// Writes `Camera.ViewportSize` for the workspace's current camera.
///
/// `ViewportSize` is read-only to scripts, so this is an engine-side update
/// through [`rbx_dom::Instance::load_property`]; script reads and
/// `GetPropertyChangedSignal` still observe it. A tree without a `Workspace`
/// or a current camera is not an error: the place may legitimately not render.
pub(crate) fn write_camera_viewport(engine: &Engine, size: Vector2) -> Result<(), PlayError> {
    let dom = engine.context().dom();
    let root = dom.root();
    let Some(workspace) = root.find_service("Workspace").map_err(PlayError::Dom)? else {
        return Ok(());
    };
    let Some(Variant::Ref(Some(referent))) = workspace.get_property("CurrentCamera") else {
        return Ok(());
    };
    let Some(camera) = dom.instance(referent) else {
        return Ok(());
    };
    if camera.class_name() != "Camera" {
        return Ok(());
    }
    camera
        .load_property("ViewportSize", Variant::Vector2(size))
        .map_err(PlayError::Dom)
}

#[cfg(test)]
mod tests {
    use super::{PlayHost, SessionClientView, write_camera_viewport};
    use crate::engine::{Engine, PlaceClasses, Session};
    use rbx_dom::Dom;
    use rbx_math::Vector2;
    use rbx_script::ScriptContextKind;
    use rbx_variant::Variant;

    /// A place with a `Workspace` and a current `Camera`, but no content.
    fn camera_place() -> Dom {
        let dom = Dom::new(PlaceClasses::default());
        let root = dom.root();
        let workspace = root
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("workspace service");
        let camera = dom.new_instance("Camera").expect("camera instance");
        camera
            .set_parent(Some(&workspace))
            .expect("parent the camera");
        workspace
            .set_property("CurrentCamera", Variant::Ref(Some(camera.referent())))
            .expect("set the current camera");
        dom
    }

    #[test]
    fn a_resize_writes_the_current_camera_viewport_size() {
        let engine = Engine::new(camera_place(), ScriptContextKind::Client).expect("engine");
        write_camera_viewport(&engine, Vector2::new(800.0, 600.0)).expect("viewport write");
        let dom = engine.context().dom();
        let workspace = dom
            .root()
            .find_service("Workspace")
            .expect("workspace lookup")
            .expect("workspace service");
        let Some(Variant::Ref(Some(referent))) = workspace.get_property("CurrentCamera") else {
            panic!("the current camera disappeared");
        };
        let camera = dom.instance(referent).expect("camera");
        assert_eq!(
            camera.get_property("ViewportSize"),
            Some(Variant::Vector2(Vector2::new(800.0, 600.0)))
        );
    }

    #[test]
    fn a_place_without_a_camera_accepts_a_viewport_write() {
        let dom = Dom::new(PlaceClasses::default());
        dom.root()
            .get_service("Workspace")
            .expect("workspace lookup")
            .expect("workspace service");
        let engine = Engine::new(dom, ScriptContextKind::Client).expect("engine");
        write_camera_viewport(&engine, Vector2::new(320.0, 200.0)).expect("no camera is fine");
    }

    #[test]
    fn a_session_view_accepts_a_client_size_and_reports_healthy() {
        let session = Session::new(camera_place(), 1, 1.0 / 60.0).expect("session");
        let mut view = SessionClientView::new(session);
        view.set_client_size(Vector2::new(640.0, 480.0))
            .expect("viewport write");
        assert!(view.health().is_ok());
    }
}
