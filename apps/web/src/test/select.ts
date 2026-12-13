import { screen, within } from "@testing-library/react";
import type { UserEvent } from "@testing-library/user-event";

/** Open the select/combobox named `trigger` and pick the option `name`. */
export async function chooseOption(
  user: UserEvent,
  trigger: HTMLElement,
  name: string | RegExp,
) {
  await user.click(trigger);
  await user.click(await screen.findByRole("option", { name }));
}

/** Labels of every option offered by the select/combobox `trigger`. */
export async function optionTexts(user: UserEvent, trigger: HTMLElement) {
  await user.click(trigger);
  const list = await screen.findByRole("listbox");
  const texts = within(list)
    .getAllByRole("option")
    .map((o) => o.textContent ?? "");
  await user.keyboard("{Escape}");
  return texts;
}
