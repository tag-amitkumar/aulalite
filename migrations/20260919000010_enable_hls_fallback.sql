-- Turn on the HLS fallback for live sessions.
--
-- WebRTC stays the primary, low-latency path. This flag only decides whether
-- the join response also carries an HLS URL that a viewer may switch to *after*
-- its WebRTC peer connection has actually failed.
--
-- Why this is now the right default: WebRTC media is UDP straight to MediaMTX's
-- ICE port, so it only works where that port is reachable. On this deployment
-- the node sits behind carrier-grade NAT — the ISP's first hop is RFC1918
-- (10.240.12.49) and the NAT does not preserve ports (local 51999 mapped to
-- public 17712, local 52000 to 25624) — so no inbound UDP can be delivered to a
-- fixed port and no port-forward can fix it. Any student off this LAN therefore
-- fails ICE and, before the fallback existed, sat on a spinner for the whole
-- class. HLS reaches them over the same HTTPS edge that already serves the app.
--
-- `false` remains meaningful: set it per-session to force WebRTC-only where the
-- extra HLS latency is unacceptable and every viewer is known to be reachable.
--
-- Non-destructive: flips a boolean and touches no session, recording, or user
-- data. Sessions that have already ended are left alone — their flag is history.

ALTER TABLE live_sessions
    ALTER COLUMN hls_fallback_enabled SET DEFAULT true;

UPDATE live_sessions
   SET hls_fallback_enabled = true
 WHERE status <> 'ended'
   AND hls_fallback_enabled = false;

COMMENT ON COLUMN live_sessions.hls_fallback_enabled IS
    'When true, the join response includes HLS URLs a viewer may fall back to '
    'after its WebRTC connection fails. WebRTC remains the primary path.';
