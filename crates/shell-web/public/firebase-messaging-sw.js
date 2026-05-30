// Firebase Cloud Messaging service worker (background push).
//
// Served at the origin root (/firebase-messaging-sw.js) so it can control the
// whole scope. Uses the Firebase *compat* SDK because service workers cannot
// use ES-module imports portably; importScripts loads the classic builds.
//
// The config below is the same PUBLISHABLE web config the app uses in
// index.html. There are no secrets here — these values ship to every browser.
// Keep them in sync with window.__AULALITE_FIREBASE_* in index.html.
//
// Background messages (received while the tab is closed/backgrounded) are
// surfaced via showNotification. Foreground messages are handled by the page
// itself (see fcm-bridge.js onMessage).
/* eslint-disable no-undef */

importScripts(
  "https://www.gstatic.com/firebasejs/10.13.0/firebase-app-compat.js"
);
importScripts(
  "https://www.gstatic.com/firebasejs/10.13.0/firebase-messaging-compat.js"
);

firebase.initializeApp({
  apiKey: "AIzaSyCGA-RCeTZMbPcd3-OSdhVz3ejGa1jfLHQ",
  authDomain: "elementors-206db.firebaseapp.com",
  projectId: "elementors-206db",
});

const messaging = firebase.messaging();

messaging.onBackgroundMessage(function (payload) {
  const notification = payload.notification || {};
  const title = notification.title || "AulaLite";
  const options = {
    body: notification.body || "",
    icon: "/assets/brand/aulalite-mark.svg",
    badge: "/assets/brand/aulalite-mark.svg",
    data: payload.data || {},
  };
  return self.registration.showNotification(title, options);
});
