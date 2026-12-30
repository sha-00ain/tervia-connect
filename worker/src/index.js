// Tervia Connect cloud: joins one host and one viewer by forwarding WebSocket messages.
import { DurableObject } from 'cloudflare:workers';
import { Account } from './account.js';

export { Account };

export class Room extends DurableObject {
  fetch(request) {
    const role = new URL(request.url).pathname.split('/')[2];
    const [client, server] = Object.values(new WebSocketPair());
    // A second viewer must never join a session that is already signed in.
    if (role === 'view' && (this.ctx.getWebSockets('view').length || !this.ctx.getWebSockets('host').length)) {
      server.accept();
      server.close(4001, 'host offline or busy');
    } else {
      if (role === 'host') this.closeAll('host', 'view');
      this.ctx.acceptWebSocket(server, [role]);
    }
    return new Response(null, { status: 101, webSocket: client });
  }
  online() {
    return this.ctx.getWebSockets('host').length > 0;
  }
  closeAll(...roles) {
    for (const role of roles) for (const ws of this.ctx.getWebSockets(role)) try { ws.close(4000, 'session ended'); } catch {}
  }
  webSocketMessage(ws, message) {
    const other = this.ctx.getTags(ws)[0] === 'host' ? 'view' : 'host';
    for (const peer of this.ctx.getWebSockets(other)) try { peer.send(message); } catch {}
  }
  // When either side leaves, the session is over for both.
  webSocketClose(ws) {
    this.closeAll(this.ctx.getTags(ws)[0] === 'host' ? 'view' : 'host');
    try { ws.close(1000); } catch {}
  }
}

export default {
  async fetch(request, env) {
    const url = new URL(request.url);
    if (url.pathname === '/account' && request.method === 'POST') {
      const cors = { headers: { 'Access-Control-Allow-Origin': '*' } };
      const body = await request.text();
      let data;
      try { data = JSON.parse(body.length <= 50000 ? body : ''); } catch { return Response.json({ error: 'Bad request' }, cors); }
      if (!/^[a-z0-9_.-]{3,40}$/.test(data?.user)) return Response.json({ error: 'Use 3 to 40 letters or digits' }, cors);
      const own = env.ACCOUNT.get(env.ACCOUNT.idFromName(data.user));
      if (data.action !== 'team') return Response.json(await own.handle(data), cors);
      // Sign in with your own account first, then ask the team owner's account.
      const me = await own.handle({ action: 'load', password: data.password });
      if (me.error) return Response.json(me, cors);
      if (!/^[a-z0-9_.-]{3,40}$/.test(data.owner)) return Response.json({ error: 'Enter the team owner' }, cors);
      return Response.json(await env.ACCOUNT.get(env.ACCOUNT.idFromName(data.owner)).shared(data.user), cors);
    }
    if (url.pathname === '/online') {
      const room = url.searchParams.get('room') ?? '';
      const online = /^[0-9a-f]{32}$/.test(room) && await env.ROOM.get(env.ROOM.idFromName(room)).online();
      return Response.json({ online }, { headers: { 'Access-Control-Allow-Origin': '*' } });
    }
    if (url.pathname === '/ice') {
      const stun = { iceServers: [{ urls: 'stun:stun.cloudflare.com:3478' }] };
      const room = url.searchParams.get('room') ?? '';
      // Relay credentials are only given out for a room whose host is online.
      const metered = env.METERED_APP && env.METERED_API_KEY;
      if ((!metered && !env.TURN_KEY_ID) || !/^[0-9a-f]{32}$/.test(room) || !(await env.ROOM.get(env.ROOM.idFromName(room)).online())) return Response.json(stun);
      // Metered (Open Relay) has a free plan; Cloudflare TURN asks for a payment card.
      if (metered) {
        const got = await fetch(`https://${env.METERED_APP}.metered.live/api/v1/turn/credentials?apiKey=${env.METERED_API_KEY}`);
        return Response.json(got.ok ? { iceServers: [...stun.iceServers, ...await got.json()] } : stun);
      }
      const reply = await fetch(`https://rtc.live.cloudflare.com/v1/turn/keys/${env.TURN_KEY_ID}/credentials/generate-ice-servers`, {
        method: 'POST',
        headers: { Authorization: `Bearer ${env.TURN_KEY_API_TOKEN}`, 'Content-Type': 'application/json' },
        body: JSON.stringify({ ttl: 14400 })
      });
      return Response.json(reply.ok ? await reply.json() : stun);
    }
    const match = url.pathname.match(/^\/ws\/(host|view)\/([0-9a-f]{32})$/);
    if (!match) return env.ASSETS.fetch(request);
    if (request.headers.get('Upgrade') !== 'websocket') return new Response('WebSocket only', { status: 426 });
    const [, role, id] = match;
    if (role === 'host') {
      // Only the holder of the key can claim its room: the room id is the key's hash.
      const hash = await crypto.subtle.digest('SHA-256', new TextEncoder().encode(url.searchParams.get('key') ?? ''));
      const expected = [...new Uint8Array(hash)].map(b => b.toString(16).padStart(2, '0')).join('').slice(0, 32);
      if (expected !== id) return new Response('forbidden', { status: 403 });
    }
    return env.ROOM.get(env.ROOM.idFromName(id)).fetch(request);
  }
};
