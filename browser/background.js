// GrandHonor owns the options: its host sends them over native messaging whenever they change.
// The last options received stay in local storage, so video keeps the user's choice while
// GrandHonor is not installed or the port is closed.
const HOST = 'com.grandhonor.vsr';
const RETRY = 'grandhonor-retry';
// Without word from GrandHonor for this long (uninstalled), video processing switches itself off.
const ORPHANED_MS = 7 * 24 * 3600 * 1000;
let port;

function connect() {
  if (port) return;
  try {
    port = chrome.runtime.connectNative(HOST);
  } catch {
    port = undefined;
    retry(true);
    return;
  }
  port.onMessage.addListener((message) => {
    const options = { linkSeen: Date.now() };
    options.videoHdr = message?.videoHdr === true;
    options.hdrSteps = Number.isInteger(message?.hdrSteps) ? message.hdrSteps & 0x3fffffff : 0;
    for (const key of ['enabled', 'badge', 'stats', 'compare', 'npu', 'upscale', 'frameGen']) {
      if (typeof message?.[key] === 'boolean') options[key] = message[key];
    }
    if (message?.frameRate === 60 || message?.frameRate === 120) options.frameRate = message.frameRate;
    if (Number.isInteger(message?.sharpness) && message.sharpness >= 0 && message.sharpness <= 3) options.sharpness = message.sharpness;
    if (['ru', 'en', 'zh'].includes(message?.language)) options.language = message.language;
    chrome.storage.local.set(options);
  });
  port.onDisconnect.addListener(() => {
    const error = chrome.runtime.lastError?.message ?? '';
    port = undefined;
    const missing = /not found/i.test(error);
    retry(missing);
  });
}

function retry(missing) {
  chrome.storage.local.get(['linkSeen', 'firstMissing'], ({ linkSeen, firstMissing }) => {
    if (port) return;
    const now = Date.now();
    const since = linkSeen ?? firstMissing ?? now;
    if (missing && linkSeen == null && firstMissing == null) {
      chrome.storage.local.set({ firstMissing: now });
    }
    if (missing && now - since >= ORPHANED_MS) {
      chrome.storage.local.set({ enabled: false });
      chrome.alarms.clear(RETRY);
      return;
    }
    chrome.alarms.create(RETRY, { delayInMinutes: missing ? 60 : 0.5 });
  });
}

chrome.alarms.onAlarm.addListener((alarm) => { if (alarm.name === RETRY) connect(); });
// Every page with a video wakes the worker, so a link registered meanwhile is found at once.
chrome.runtime.onMessage.addListener((message) => { if (message === 'grandhonor-link') connect(); });
chrome.runtime.onStartup.addListener(connect);
chrome.runtime.onInstalled.addListener(connect);
connect();
