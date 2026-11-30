(() => {
    const { listen } = window.__TAURI__.event;
    const { invoke } = window.__TAURI__.core;

    let onStatus = null;
    let onUpdate = null;
    let liveStatusSeen = false;
    let liveUpdateSeen = false;
    let replayQueued = false;

    function queueReplay() {
        if (replayQueued) return;
        replayQueued = true;
        queueMicrotask(async () => {
            try {
                const snap = await invoke('get_state');
                if (onStatus && !liveStatusSeen) onStatus(snap.discord);
                if (onUpdate && !liveUpdateSeen && snap.player) onUpdate(snap.player);
            } catch (err) {
                console.error('get_state failed', err);
            }
        });
    }

    window.api = {
        onUpdate(cb) {
            onUpdate = cb;
            listen('player-update', (e) => { liveUpdateSeen = true; cb(e.payload); });
            queueReplay();
        },
        onStatus(cb) {
            onStatus = cb;
            listen('discord-status', (e) => { liveStatusSeen = true; cb(e.payload); });
            queueReplay();
        },
        minimize: () => invoke('hide_window'),
        close:    () => invoke('hide_window'),
    };
})();
