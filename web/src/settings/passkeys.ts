import { api, isApiRequestError, confirmRecentSignIn } from '../shared/runtime';

type Started = {
  ceremony_id: string;
  options: { publicKey: PublicKeyCredentialCreationOptionsJSON };
};

// Adds a passkey to the signed-in account. The server wants a recent
// sign-in first; requests under /auth/ are not retried after the shared
// "Confirm it is you" prompt on their own, so this asks for it here and then
// starts again.
export async function registerPasskey() {
  const start = () => api<Started>('/auth/passkeys/register/start', { method: 'POST' });
  let started: Started;
  try {
    started = await start();
  } catch (error) {
    if (!isApiRequestError(error) || error.code !== 'recent_authentication_required') throw error;
    await confirmRecentSignIn();
    started = await start();
  }
  const publicKey = PublicKeyCredential.parseCreationOptionsFromJSON(started.options.publicKey);
  let credential: PublicKeyCredential | null;
  try {
    credential = (await navigator.credentials.create({ publicKey })) as PublicKeyCredential | null;
  } catch (error) {
    if (
      error instanceof DOMException &&
      (error.name === 'NotAllowedError' || error.name === 'AbortError')
    )
      throw new Error('No passkey was added: the request was cancelled or timed out.');
    if (error instanceof DOMException && error.name === 'InvalidStateError')
      throw new Error('This device already has a passkey for your account.');
    throw error;
  }
  if (!credential) throw new Error('No passkey was added: the request was cancelled.');
  await api('/auth/passkeys/register/finish', {
    method: 'POST',
    body: JSON.stringify({ ceremony_id: started.ceremony_id, credential: credential.toJSON() }),
  });
}
