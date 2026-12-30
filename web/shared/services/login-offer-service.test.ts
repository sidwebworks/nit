import { expect, test } from "bun:test";
import type { AboutNit } from "../server/nit";
import { fakeToasts } from "./fake-toasts";
import { LoginOfferService } from "./login-offer-service";
import { NotificationService } from "./notification-service";

function setUp(offerLogin: boolean) {
  const { manager, toasts } = fakeToasts();
  const asked: string[] = [];
  const offers = new LoginOfferService(new NotificationService(manager), {
    about: async () => ({ offerLogin }) as AboutNit,
    setLoginService: async (on) => void asked.push(`login ${on}`),
    declineLogin: async () => void asked.push("declined"),
  });
  return { offers, toasts, asked };
}

test("offered once, and only when the server says to", async () => {
  const no = setUp(false);
  await no.offers.offer();
  expect(no.toasts).toEqual([]);
  const yes = setUp(true);
  await yes.offers.offer();
  await yes.offers.offer();
  expect(yes.toasts.map((t) => t.title)).toEqual(["Start nit when you log in?"]);
});

test("taking it turns it on and isn't a no as well; dismissing it says no", async () => {
  const taken = setUp(true);
  await taken.offers.offer();
  taken.toasts[0]?.actionProps?.onClick?.();
  expect(taken.asked).toEqual(["login true"]);
  const dismissed = setUp(true);
  await dismissed.offers.offer();
  dismissed.toasts[0]?.onClose?.();
  expect(dismissed.asked).toEqual(["declined"]);
});
