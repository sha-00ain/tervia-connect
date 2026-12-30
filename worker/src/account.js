// One Durable Object per user name: a password-protected list of device links.
import { DurableObject } from 'cloudflare:workers';

const hex = buf => [...new Uint8Array(buf)].map(b => b.toString(16).padStart(2, '0')).join('');
async function derive(password, salt) {
  const key = await crypto.subtle.importKey('raw', new TextEncoder().encode(password), 'PBKDF2', false, ['deriveBits']);
  return hex(await crypto.subtle.deriveBits({ name: 'PBKDF2', hash: 'SHA-256', salt: new TextEncoder().encode(salt), iterations: 100000 }, key, 256));
}

export class Account extends DurableObject {
  // Devices shared with a signed-in team member.
  async shared(member) {
    const members = (await this.ctx.storage.get('members')) ?? [];
    return members.includes(member) ? { devices: (await this.ctx.storage.get('devices')) ?? [] } : { error: 'You are not in that team' };
  }

  async handle({ action, password, devices, members }) {
    const store = this.ctx.storage;
    if (typeof password !== 'string' || password.length < 8 || password.length > 200) return { error: 'Password needs 8 or more characters' };
    let user = await store.get('user');
    if (action === 'register') {
      if (user) return { error: 'That name is taken' };
      const salt = crypto.randomUUID();
      await store.put('user', { salt, hash: await derive(password, salt) });
      return { devices: [] };
    }
    const guard = (await store.get('guard')) ?? { fails: 0, until: 0 };
    if (Date.now() < guard.until) return { error: 'Too many attempts. Try again later.' };
    if (!user || (await derive(password, user.salt)) !== user.hash) {
      const fails = guard.fails + 1;
      await store.put('guard', fails >= 5 ? { fails: 0, until: Date.now() + 900000 } : { fails, until: 0 });
      return { error: 'Wrong name or password' };
    }
    await store.put('guard', { fails: 0, until: 0 });
    if (action === 'save') {
      if (!Array.isArray(devices) || devices.length > 100 || !devices.every(d => typeof d?.name === 'string' && d.name.length <= 100 && typeof d?.url === 'string' && d.url.length <= 300 && d.url.startsWith('https://')))
        return { error: 'Invalid device list' };
      await store.put('devices', devices.map(d => ({ name: d.name, url: d.url })));
    }
    if (action === 'members') {
      if (!Array.isArray(members) || members.length > 50 || !members.every(m => /^[a-z0-9_.-]{3,40}$/.test(m)))
        return { error: 'Invalid member list' };
      await store.put('members', members);
    }
    return { devices: (await store.get('devices')) ?? [], members: (await store.get('members')) ?? [] };
  }
}
