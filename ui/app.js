const titleEl   = document.getElementById('np-title');
const artistEl  = document.getElementById('np-artist');
const numEl     = document.getElementById('np-num');
const barEl     = document.getElementById('np-bar');
const mhStatus  = document.getElementById('mh-status');
const bridgeEl  = document.getElementById('bridge-text');
const artEl     = document.getElementById('art');
const coverEl   = document.getElementById('cover');

document.getElementById('btn-min').addEventListener('click', () => window.api.minimize());
document.getElementById('btn-close').addEventListener('click', () => window.api.close());

let bridgeOpen = false;
let isPaused = false;
let trackCount = 0;
let progressTimer = null;
let progressData = null;

function refreshMasthead() {
    const online = bridgeOpen;
    mhStatus.classList.toggle('offline', !online);
    mhStatus.classList.toggle('paused', online && isPaused);
    mhStatus.title = !online ? 'Не в сети' : isPaused ? 'На паузе' : 'В эфире';
}

const fmtNum = (n) => n <= 0 ? '—' : String(n).padStart(2, '0');

function setCover(url) {
    if (url && /^https?:\/\//.test(url)) {
        coverEl.onload  = () => {
            coverEl.style.opacity = 1;
            artEl.classList.add('has-cover');
        };
        coverEl.onerror = () => {
            coverEl.style.opacity = 0;
            artEl.classList.remove('has-cover');
        };
        coverEl.src = url;
    } else {
        coverEl.removeAttribute('src');
        coverEl.style.opacity = 0;
        artEl.classList.remove('has-cover');
    }
}

function setArtistLabel(text) {
    const t = (text || '').toString().trim();
    const normalized = t.replace(/\s*,\s*/g, ', ');
    artistEl.textContent = t ? normalized.toUpperCase() : 'ОЖИДАНИЕ';
}

function stopProgress() {
    if (progressTimer) { clearInterval(progressTimer); progressTimer = null; }
    progressData = null;
    barEl.style.width = '0%';
}

function startProgress(startMs, endMs) {
    stopProgress();
    if (!startMs || !endMs || endMs <= startMs) {
        barEl.style.width = '38%';
        return;
    }
    progressData = { start: startMs, end: endMs, frozenPct: null };
    const tick = () => {
        if (isPaused) return;
        const now = Date.now();
        const pct = Math.max(0, Math.min(100, ((now - progressData.start) / (progressData.end - progressData.start)) * 100));
        barEl.style.width = pct.toFixed(2) + '%';
    };
    tick();
    progressTimer = setInterval(tick, 500);
}

function toMs(v) {
    if (!v) return 0;
    const n = Number(v);
    return n < 1e12 ? n * 1000 : n;
}

window.api.onUpdate((data) => {
    if (typeof data.trackNo === 'number') trackCount = data.trackNo;

    if (data.clear) {
        titleEl.textContent  = 'ничего не играет';
        setArtistLabel(null);
        numEl.textContent = fmtNum(trackCount);
        setCover(null);
        stopProgress();
        isPaused = false;
        refreshMasthead();
        return;
    }

    const title  = data.details || 'неизвестный трек';
    const artist = data.state   || 'неизвестный артист';
    titleEl.textContent = title;
    setArtistLabel(artist);

    isPaused = data.smallImageKey === 'pause_icon';
    refreshMasthead();

    numEl.textContent = fmtNum(trackCount);

    setCover(data.imageUrl);
    startProgress(toMs(data.startTimestamp), toMs(data.endTimestamp));
});

window.api.onStatus((isOnline) => {
    const online = !!isOnline;
    bridgeEl.textContent = online ? 'МОСТ → ОТКРЫТ' : 'МОСТ → ЗАКРЫТ';

    if (online && !bridgeOpen) {
        trackCount = 0;
        numEl.textContent = fmtNum(trackCount);
    }
    if (!online) {
        isPaused = false;
    }
    bridgeOpen = online;
    refreshMasthead();
});
