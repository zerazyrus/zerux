/** Four digits to compare on both screens, so nobody else is approved in this device's place. */
export const makeVerificationCode = () =>
  String(1000 + (crypto.getRandomValues(new Uint32Array(1))[0]! % 9000));
