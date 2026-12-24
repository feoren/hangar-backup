/** Whether an address leads to this very computer only, so no other one can use it. */
export const isLocalHost = (hostname: string) => /^(localhost|127\..*|\[::1\])$/.test(hostname);
