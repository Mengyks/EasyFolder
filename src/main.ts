import "./shared/styles/tokens.css";
import { mountWindow } from "./shared/mountWindow";
import { WINDOW_LABELS } from "./shared/windowLabels";
import PopupRoot from "./popup/PopupRoot.vue";
import RenameRoot from "./rename/RenameRoot.vue";
import ToastRoot from "./toast/ToastRoot.vue";
import AppPickerRoot from "./app-picker/AppPickerRoot.vue";
import SettingsRoot from "./settings/SettingsRoot.vue";
import ContractHarness from "./dev/ContractHarness.vue";

void mountWindow(
  {
    [WINDOW_LABELS.popup]: PopupRoot,
    [WINDOW_LABELS.rename]: RenameRoot,
    [WINDOW_LABELS.toast]: ToastRoot,
    [WINDOW_LABELS.appPicker]: AppPickerRoot,
    [WINDOW_LABELS.settings]: SettingsRoot,
  },
  ContractHarness,
);
