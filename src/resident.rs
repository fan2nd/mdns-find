use anyhow::Result;
use tao::{
    event::Event,
    event_loop::{ControlFlow, EventLoopBuilder},
    platform::{
        macos::{ActivationPolicy, EventLoopExtMacOS},
        run_return::EventLoopExtRunReturn,
    },
};
use tokio::{runtime::Runtime, task::JoinHandle};
use tray_icon::{
    Icon, TrayIconBuilder,
    menu::{Menu, MenuEvent, MenuItem},
};

enum Action {
    Menu(MenuEvent),
    Stopped(Result<()>),
}

fn icon() -> Result<Icon> {
    let mut pixels = vec![0; 36 * 36 * 4];
    for y in 0i32..36 {
        for x in 0i32..36 {
            let dx = (x - 18).abs();
            let node =
                (dx * dx + (y - 8).pow(2)) <= 36 || ((dx - 12).pow(2) + (y - 27).pow(2)) <= 30;
            if node || ((8..27).contains(&y) && (dx * 19 - 12 * (y - 8)).abs() < 36) {
                pixels[((36 * y + x) * 4 + 3) as usize] = 255;
            }
        }
    }
    Ok(Icon::from_rgba(pixels, 36, 36)?)
}

pub fn run(runtime: &Runtime, task: JoinHandle<std::io::Result<()>>) -> Result<()> {
    let mut events = EventLoopBuilder::<Action>::with_user_event().build();
    events.set_activation_policy(ActivationPolicy::Accessory);
    let menu = Menu::new();
    let open = MenuItem::with_id("open", "打开局域网服务", true, None);
    let quit = MenuItem::with_id("quit", "退出 MdnsFind", true, None);
    menu.append_items(&[&open, &quit])?;
    let _tray = TrayIconBuilder::new()
        .with_menu(Box::new(menu))
        .with_icon(icon()?)
        .with_icon_as_template(true)
        .with_tooltip("MdnsFind")
        .with_menu_on_left_click(true)
        .build()?;
    let proxy = events.create_proxy();
    MenuEvent::set_event_handler(Some(move |event| {
        let _ = proxy.send_event(Action::Menu(event));
    }));
    let proxy = events.create_proxy();
    runtime.spawn(async move {
        let result = match task.await {
            Ok(result) => result.map_err(Into::into),
            Err(error) => Err(error.into()),
        };
        let _ = proxy.send_event(Action::Stopped(result));
    });
    let mut outcome = Ok(());
    events.run_return(|event, _, flow| {
        *flow = ControlFlow::Wait;
        match event {
            Event::UserEvent(Action::Stopped(result)) => {
                outcome = result;
                *flow = ControlFlow::Exit;
            }
            Event::UserEvent(Action::Menu(event)) => match event.id.as_ref() {
                "open" => {
                    if let Err(err) = webbrowser::open("http://localhost/") {
                        rfd::MessageDialog::new()
                            .set_title("MdnsFind")
                            .set_description(err.to_string())
                            .show();
                    }
                }
                "quit" => *flow = ControlFlow::Exit,
                _ => {}
            },
            _ => {}
        }
    });
    outcome
}
