//! Who is in the songs of the list just now, as far as their servers tell.

use moss_project_session::SavedServer;

use super::{Page, Recent, StartWindow, online_person};
use crate::project_window::people_panel::PersonData;

impl StartWindow {
    /// Join lists the sessions of all servers. Else only those are asked that have a song of
    /// the list.
    pub(super) fn asks(&self, server: &SavedServer) -> bool {
        let mut songs = self.data.recents.iter();
        matches!(self.page, Page::Join(_)) || songs.any(|song| self.connects(song, server))
    }

    /// Whether this song connects to this server when it opens.
    fn connects(&self, song: &Recent, server: &SavedServer) -> bool {
        let Some(copy) = song.shared.as_ref().filter(|copy| !copy.left) else {
            return false;
        };
        let address = server.address();
        let Some(profile) = &self.profile else {
            return false;
        };
        copy.server.eq_ignore_ascii_case(&address.to_string())
            && profile.connection_to(address, copy.project) == Some(true)
    }

    /// Whoever has been in this song or is in it now, except the one who uses this Mac.
    /// `None` until the song is read, because only then their colours are known.
    pub(super) fn people_in(&self, song: &Recent) -> Option<Vec<PersonData>> {
        let picture = self.pictures.get(&song.path)?.as_ref().ok()?;
        let mut people = picture.people.clone();
        let me = picture
            .me
            .or_else(|| self.profile.as_ref().map(|it| it.me().id));
        let me = me.map(|id| id.to_bytes());
        for person in self.online(song).filter(|it| Some(it.id) != me) {
            match people.iter_mut().find(|it| it.id == person.id) {
                Some(known) => known.online = true,
                None => people.push(online_person(person)),
            }
        }
        // There may be no room for all of them.
        if people.len() > 2 {
            people.sort_by_key(|it| !it.online);
        }
        Some(people)
    }

    fn online(&self, song: &Recent) -> impl Iterator<Item = &moss_sharing::Person> {
        let mut groups = self.groups.iter();
        let group = groups.find(|it| self.connects(song, &it.server));
        let project = song.shared.as_ref().map(|copy| copy.project);
        let sessions = group.into_iter().flat_map(|it| &it.sessions);
        let session = sessions.filter(move |it| Some(it.project) == project);
        session.flat_map(|it| &it.people)
    }
}

#[cfg(test)]
mod tests {
    use super::super::session_tests::wait_for;
    use super::super::*;
    use crate::presenters::support::{Rig, TempFolder, attempts, until};
    use gpui::TestAppContext;
    use moss_project_session::Session;
    use std::net::TcpListener;

    fn recent(path: PathBuf, shared: Option<SharedCopy>) -> Recent {
        Recent {
            name: "Song".into(),
            path,
            id: None,
            missing: false,
            can_trash: true,
            shared,
            when: "Today".into(),
            shared_with: vec![],
        }
    }

    fn with_songs(recents: Vec<Recent>) -> StartData {
        StartData {
            recents,
            ..StartData::without_recents("Music".into())
        }
    }

    #[gpui::test]
    fn a_dot_shows_who_else_is_in_the_song(cx: &mut TestAppContext) {
        let [mut jo, mut sam] = [Rig::new("Jo"), Rig::without_project("Sam")];
        let folder = jo.folder().join("server");
        let server = moss_sharing::Server::start_with_key(folder, 0, Some([7; 32])).unwrap();
        let link = ServerLink {
            address: server.address().into(),
            key: [7; 32],
        };
        for rig in [&jo, &sam] {
            rig.profile.add_server(link.clone().into()).unwrap();
        }
        jo.share().unwrap();
        jo.until("listed", |s| s.sharing().listed == Some(true));
        let invite = jo.sharing().invite.clone().unwrap();
        sam.join(&invite);
        until([&mut jo, &mut sam], "together", |[jo, sam]| {
            [jo, sam]
                .iter()
                .all(|s| s.people().len() == 2 && s.sharing().unsent == 0)
        });

        let song = recent(sam.song(), Session::shared_project(&sam.song()));
        assert!(song.shared.is_some());
        let profile = sam.profile.clone();
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(with_songs(vec![song]), true, window, cx)
                .with_profile(profile, window, cx)
        });
        cx.update(|window, _| window.activate_window());
        let people = |view: &StartWindow| -> Vec<(String, bool)> {
            let people = view.people_in(&view.data.recents[0]).into_iter().flatten();
            people.map(|it| (it.name, it.online)).collect()
        };
        wait_for(&view, cx, |it| people(it) == [("Jo".into(), true)]);
        let both = |view: &StartWindow| view.groups[0].sessions[0].people.len() == 2;
        assert!(
            cx.read(|cx| both(view.read(cx))),
            "the server lists Sam, too"
        );
        jo.close();
        for () in attempts() {
            cx.executor().advance_clock(Duration::from_secs(10));
            cx.run_until_parked();
            if cx.read(|cx| people(view.read(cx))) == [("Jo".into(), false)] {
                return;
            }
            std::thread::sleep(Duration::from_millis(20));
        }
        panic!("Jo is still online");
    }

    /// The folder can be from another profile, which has another id for the same person.
    #[gpui::test]
    fn whoever_uses_this_mac_is_not_somebody_else(cx: &mut TestAppContext) {
        let mut jo = Rig::new("Jo");
        let me = jo.profile.me().id;
        let copy = SharedCopy {
            server: "127.0.0.1:4050".into(),
            project: [1; 16],
            person: me,
            left: false,
        };
        jo.close();
        let other = Rig::without_project("Jo");
        let server = SavedServer::from(ServerLink {
            address: copy.server.parse::<std::net::SocketAddr>().unwrap().into(),
            key: [7; 32],
        });
        other.profile.add_server(server.clone()).unwrap();
        let person = |id| moss_sharing::Person {
            id,
            name: "Jo".into(),
            colour: 0,
            status: Vec::new(),
        };
        let session = ListedSession {
            project: copy.project,
            secret: [0; 32],
            name: "Song".into(),
            people: vec![person(me.to_bytes())],
            changed: 1,
        };
        let song = recent(jo.song(), Some(copy));
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(with_songs(vec![song]), false, window, cx)
        });
        view.update(cx, |view, _| {
            view.profile = Some(other.profile.clone());
            view.groups = vec![Group {
                sessions: vec![session],
                ..Group::new(server)
            }];
            let song = &view.data.recents[0];
            assert_eq!(view.online(song).count(), 1);
            let people = view.people_in(song).unwrap();
            assert!(people.is_empty(), "{:?}", people[0].name);
        });
    }

    /// The listeners never answer, so a request that was sent stays there.
    #[gpui::test]
    fn only_the_servers_of_songs_that_connect_are_asked(cx: &mut TestAppContext) {
        let folder = TempFolder::new("asked");
        let offline = "songs.moss.test:443";
        let decision = format!("server.connect = {:032x} {offline} false\n", 2);
        std::fs::write(folder.path().join("profile.txt"), decision).unwrap();
        let profile = Rc::new(Profile::open(folder.path()).unwrap().0);
        let offline_server = SavedServer::parse(offline, &"ab".repeat(32));
        profile.add_server(offline_server.unwrap()).unwrap();
        let listeners = [(); 3].map(|()| TcpListener::bind("127.0.0.1:0").unwrap());
        let addresses = listeners.each_ref().map(|it| it.local_addr().unwrap());
        for address in addresses {
            let (address, key) = (address.into(), [8; 32]);
            let link = ServerLink { address, key };
            profile.add_server(link.into()).unwrap();
        }
        let [open, left, unused] = &addresses.map(|it| it.to_string());
        let songs = [
            (0, open.as_str(), false),
            (1, left, true),
            (2, offline, false),
        ];
        let songs = songs.map(|(id, server, left)| {
            let shared = SharedCopy {
                server: server.into(),
                project: u128::to_be_bytes(id),
                person: PersonId::from_raw(1),
                left,
            };
            recent(format!("{id}.moss").into(), Some(shared))
        });
        let (view, cx) = cx.add_window_view(|window, cx| {
            StartWindow::new(with_songs(songs.into()), false, window, cx)
                .with_profile(profile, window, cx)
        });
        let is_asked = |server: &str| {
            let of = |it: &&Group| it.server.address().to_string() == server;
            view.read_with(cx, |it, _| {
                it.groups.iter().find(of).unwrap().request.is_some()
            })
        };
        let asked = [open, left, unused, offline].map(is_asked);
        assert_eq!(asked, [true, false, false, false]);
    }
}
