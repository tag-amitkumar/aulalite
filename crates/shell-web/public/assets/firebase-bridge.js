// Loaded as a module script to avoid bundler complexity in Phase 0.
// Exposes a small global `window.aula.fb` that Rust calls via wasm-bindgen.

import { initializeApp } from "https://www.gstatic.com/firebasejs/10.13.0/firebase-app.js";
import {
  getAuth,
  signInWithEmailAndPassword,
  createUserWithEmailAndPassword,
  sendPasswordResetEmail,
  signOut,
  onIdTokenChanged,
} from "https://www.gstatic.com/firebasejs/10.13.0/firebase-auth.js";

const firebaseConfig = {
  apiKey: window.__AULALITE_FIREBASE_API_KEY__,
  authDomain: window.__AULALITE_FIREBASE_AUTH_DOMAIN__,
  projectId: window.__AULALITE_FIREBASE_PROJECT_ID__,
};

const app = initializeApp(firebaseConfig);
const auth = getAuth(app);

window.aula = window.aula || {};
window.aula.fb = {
  async signIn(email, password) {
    const credential = await signInWithEmailAndPassword(auth, email, password);
    return credential.user.getIdToken();
  },

  async signUp(email, password) {
    const credential = await createUserWithEmailAndPassword(auth, email, password);
    return credential.user.getIdToken();
  },

  async signOut() {
    await signOut(auth);
  },

  async forgot(email) {
    await sendPasswordResetEmail(auth, email);
  },

  async currentIdToken() {
    if (!auth.currentUser) {
      return null;
    }
    return auth.currentUser.getIdToken();
  },

  onIdTokenChanged(callback) {
    onIdTokenChanged(auth, async (user) => {
      const token = user ? await user.getIdToken() : null;
      callback(token);
    });
  },
};
