package im.weiyi.android;

import android.app.Activity;
import android.app.NotificationChannel;
import android.app.NotificationManager;
import android.app.PendingIntent;
import android.content.ClipData;
import android.content.ClipboardManager;
import android.content.Context;
import android.content.Intent;
import android.graphics.Color;
import android.os.Build;
import android.os.Bundle;
import android.os.Handler;
import android.os.Looper;
import android.text.InputType;
import android.view.Gravity;
import android.view.View;
import android.view.inputmethod.EditorInfo;
import android.view.WindowManager;
import android.widget.Button;
import android.widget.CheckBox;
import android.widget.EditText;
import android.widget.LinearLayout;
import android.widget.ScrollView;
import android.widget.TextView;

import org.json.JSONArray;
import org.json.JSONException;
import org.json.JSONObject;

import java.util.HashMap;
import java.util.Iterator;
import java.util.Locale;
import java.util.Map;
import java.util.concurrent.ExecutorService;
import java.util.concurrent.Executors;

/** Platform-View shell. Domain state and policy stay in the Rust JSON core. */
public final class MainActivity extends Activity {
    private static final int NAV_HEIGHT_DP = 56;
    private static final long REFRESH_MS = 4_000L;
    private static final String CHANNEL_ID = "weiyi_private_messages";

    private static native String nativeStep(long handle, String eventJson);
    private static native void nativeClose(long handle);

    private final Handler main = new Handler(Looper.getMainLooper());
    private final ExecutorService worker = Executors.newSingleThreadExecutor();
    private final Map<String, EditText> inputs = new HashMap<>();
    private final Map<String, CheckBox> checks = new HashMap<>();
    private KeystoreBridge keystore;
    private LinearLayout root;
    private LinearLayout body;
    private ScrollView scroll;
    private LinearLayout composer;
    private TextView title;
    private TextView notice;
    private volatile long handle;
    private volatile boolean destroyed;
    private volatile boolean foreground;
    private boolean bootstrapped;
    private boolean authPrompt;
    private JSONObject pendingAuthEvent;
    private boolean refreshScheduled;
    private boolean refreshing;
    private LinearLayout nav;
    private boolean dark;
    private String page = "", pageId = "", previousView = "";
    private boolean onRoot;
    private boolean actionPending;

    @Override
    protected void onCreate(Bundle state) {
        dark = (getResources().getConfiguration().uiMode & 48) == 32;
        setTheme(dark ? android.R.style.Theme_Material_NoActionBar : android.R.style.Theme_Material_Light_NoActionBar);
        super.onCreate(state);
        getWindow().addFlags(WindowManager.LayoutParams.FLAG_SECURE);
        if (Build.VERSION.SDK_INT >= 26) {
            getWindow().getDecorView().setImportantForAutofill(View.IMPORTANT_FOR_AUTOFILL_NO_EXCLUDE_DESCENDANTS);
        }
        keystore = new KeystoreBridge(this);
        buildShell();
        createNotificationChannel();
    }

    private void buildShell() {
        root = new LinearLayout(this);
        root.setOrientation(LinearLayout.VERTICAL);
        root.setBackgroundColor(dark ? 0xff16201e : 0xfffafcfb);
        root.setFocusableInTouchMode(true);
        root.setSaveEnabled(false);

        LinearLayout header = new LinearLayout(this);
        header.setOrientation(LinearLayout.VERTICAL);
        header.setPadding(dp(20), dp(18), dp(20), dp(10));
        title = label("OpenChat", 22);
        notice = label("", 14);
        notice.setTextColor(dark ? 0xffb6cec5 : 0xff456258);
        header.addView(title, new LinearLayout.LayoutParams(-1, -2));
        header.addView(notice, new LinearLayout.LayoutParams(-1, -2));
        root.addView(header, new LinearLayout.LayoutParams(-1, -2));

        scroll = new ScrollView(this);
        body = new LinearLayout(this);
        body.setOrientation(LinearLayout.VERTICAL);
        body.setPadding(dp(20), dp(4), dp(20), dp(24));
        body.setSaveEnabled(false);
        scroll.addView(body, new ScrollView.LayoutParams(-1, -2));
        root.addView(scroll, new LinearLayout.LayoutParams(-1, 0, 1f));

        composer = new LinearLayout(this);
        composer.setOrientation(LinearLayout.HORIZONTAL);
        composer.setGravity(Gravity.BOTTOM | Gravity.START);
        composer.setPadding(dp(12), dp(4), dp(12), dp(4));
        composer.setBackgroundColor(dark ? 0xff1d2a26 : 0xffeef4f0);
        composer.setVisibility(View.GONE);
        root.addView(composer, new LinearLayout.LayoutParams(-1, -2));

        nav = new LinearLayout(this);
        nav.setGravity(Gravity.CENTER);
        nav.setPadding(dp(8), 0, dp(8), 0);
        nav.addView(navButton("消息", "messages"), new LinearLayout.LayoutParams(0, -2, 1f));
        nav.addView(navButton("联系人", "contacts"), new LinearLayout.LayoutParams(0, -2, 1f));
        nav.addView(navButton("我", "me"), new LinearLayout.LayoutParams(0, -2, 1f));
        nav.setVisibility(View.GONE);
        root.addView(nav, new LinearLayout.LayoutParams(-1, -2));
        setContentView(root);
    }

    private Button navButton(String text, final String route) {
        Button b = new Button(this);
        b.setText(text);
        b.setAllCaps(false);
        b.setTag(route);
        b.setMinHeight(dp(NAV_HEIGHT_DP));
        b.setContentDescription(text);
        b.setBackgroundResource(android.R.drawable.list_selector_background);
        b.setOnClickListener(v -> {JSONObject args=collectValues(); merge(args,objectOf("route",route));sendEvent("open",args);});
        return b;
    }

    private TextView label(String value, float size) {
        TextView v = new TextView(this);
        v.setText(value);
        v.setTextSize(size);
        v.setTextColor(dark ? 0xffeff6f2 : 0xff18221e);
        v.setGravity(Gravity.START | Gravity.CENTER_VERTICAL);
        return v;
    }

    @Override
    protected void onResume() {
        super.onResume();
        foreground = true;
        if (!bootstrapped) {
            bootstrapped = true;
            worker.execute(this::openAndStart);
        } else if (!authPrompt) {
            sendEvent("resume", new JSONObject());
        }
        scheduleRefresh();
    }

    @Override
    protected void onPause() {
        foreground = false;
        root.setVisibility(View.INVISIBLE);
        previousView = "";
        // A Keyguard confirmation itself causes a pause; do not invalidate that request.
        if (!authPrompt && handle != 0L && !destroyed) sendEvent("background", collectValues());
        QrHardware.pause(this);
        super.onPause();
    }

    @Override
    public void onRequestPermissionsResult(int requestCode, String[] permissions, int[] grantResults) {
        if (requestCode == QrHardware.REQUEST) {
            QrHardware.permissionResult(this, grantResults);
            return;
        }
        super.onRequestPermissionsResult(requestCode, permissions, grantResults);
    }

    @Override
    protected void onDestroy() {
        destroyed = true;
        foreground = false;
        refreshScheduled = false;
        main.removeCallbacksAndMessages(null);
        QrHardware.destroy(this);
        worker.execute(() -> {
            long h = handle;
            handle = 0L;
            if (h != 0L) {
                try {
                    nativeClose(h);
                } catch (Throwable ignored) {
                    // Native shutdown is best effort during process teardown.
                }
            }
        });
        worker.shutdown();
        super.onDestroy();
    }

    @Override
    protected void onSaveInstanceState(Bundle outState) {
        // Never put message text, drafts, or other user input into a framework Bundle.
    }

    @Override public void onBackPressed() {
        if (handle == 0L || onRoot || "onboarding".equals(page)) {super.onBackPressed(); return;}
        sendEvent("back", collectValues());
    }

    private void openAndStart() {
        try {
            if (!keystore.isDeviceSecure()) {
                main.post(()->{ if(destroyed)return; bootstrapped=false; root.setVisibility(View.VISIBLE);
                    notice.setText("请先在系统设置中开启安全锁屏，再返回 OpenChat。");
                    nav.setVisibility(View.GONE);body.removeAllViews(); Button settings=new Button(this);
                    settings.setText("前往系统安全设置");settings.setOnClickListener(v->startActivity(new Intent(android.provider.Settings.ACTION_SECURITY_SETTINGS)));
                    body.addView(settings);});
                return;
            }
            KeystoreBridge.OpenedSession session = keystore.openDatabaseSession();
            handle = session.handle;
            dispatch(objectOf("action","start"));
        } catch (Throwable error) {
            showError("无法打开原有加密数据。请不要卸载或清除数据，退出后重试。");
        }
    }

    private void sendEvent(String action, JSONObject values) {
        if (destroyed) return;
        final JSONObject event = new JSONObject();
        try {
            event.put("action", action);
            event.put("values", values == null ? new JSONObject() : values);
        } catch (JSONException ignored) {
            return;
        }
        worker.execute(() -> dispatch(event));
    }

    private void dispatch(JSONObject event) {
        if (destroyed || handle == 0L) return;
        String action=event.optString("action");
        if (!foreground && ("refresh".equals(action) || "resume".equals(action))) {
            main.post(()->refreshing=false); return;
        }
        String response;
        try {
            response = nativeStep(handle, event.toString());
        } catch (Throwable error) {
            main.post(()->refreshing=false);
            showError("本机加密会话不可用，请退出后重试。");
            return;
        }
        if (response == null) return;
        final String raw = response;
        main.post(() -> {
            if ("refresh".equals(action)) refreshing=false;
            if (!destroyed && foreground && !"background".equals(action)) handleResponse(raw, event);
        });
    }

    private void handleResponse(String raw, JSONObject request) {
        try {
            JSONObject response = new JSONObject(raw);
            if (response.optBoolean("notify", false)) showPrivateNotification();
            if (!"refresh".equals(request.optString("action"))) actionPending=false;
            if (response.optBoolean("auth", false)) {
                if (authPrompt) return;
                pendingAuthEvent = objectOf("action","auth");
                authPrompt = true;
                String reason = "验证身份以继续使用敏感信息";
                if (!keystore.beginAuthentication(reason)) {
                    authPrompt = false;
                    pendingAuthEvent = null;
                    sendEvent("auth_cancel", new JSONObject());
                }
                return;
            }
            root.setVisibility(View.VISIBLE);
            boolean tick = "refresh".equals(request.optString("action"));
            response.remove("notify");String signature=response.toString();
            if (!tick || !signature.equals(previousView))
                // Keep the same EditText on same-page updates: replacing it
                // drops the IME composing span and the user's selection.
                render(response, true);
            previousView=signature;
            scheduleRefresh();
        } catch (JSONException ignored) {
            showError("页面数据无效，请退出后重试。");
        }
    }

    @Override
    protected void onActivityResult(int requestCode, int resultCode, Intent data) {
        super.onActivityResult(requestCode, resultCode, data);
        if (requestCode != KeystoreBridge.AUTH_REQUEST) return;
        JSONObject original = pendingAuthEvent;
        pendingAuthEvent = null;
        authPrompt = false;
        if (original == null) return;
        try {
            JSONObject values = original.optJSONObject("values");
            JSONObject authValues = values == null ? new JSONObject() : copy(values);
            authValues.put("pending_action", original.optString("action", ""));
            sendEvent(resultCode == RESULT_OK ? "auth_ok" : "auth_cancel", authValues);
        } catch (JSONException ignored) {
            sendEvent("auth_cancel", new JSONObject());
        }
        if (foreground) scheduleRefresh();
    }

    private void render(JSONObject response, boolean preserve) {
        String next=response.optString("route"), id=response.optString("id");
        preserve = preserve && page.equals(next) && pageId.equals(id) && !response.optBoolean("clear_inputs",false);
        String focusedKey=null;
        Map<String, EditText> reusableInputs = preserve ? new HashMap<>(inputs) : new HashMap<>();
        Map<String, int[]> selections = new HashMap<>();
        if(preserve) for (Map.Entry<String, EditText> e : inputs.entrySet()) {
            if(e.getValue().isFocused()) focusedKey=e.getKey();
            selections.put(e.getKey(), new int[]{e.getValue().getSelectionStart(), e.getValue().getSelectionEnd()});
        }
        Map<String, CheckBox> reusableChecks = preserve ? new HashMap<>(checks) : new HashMap<>();
        View anchor = preserve ? firstVisibleMessage() : null;
        int anchorOffset = anchor == null ? 0 : anchor.getTop() - scroll.getScrollY();
        boolean enterChat = !preserve && "chat".equals(next);
        page=next;pageId=id;onRoot=response.optBoolean("root",false);
        nav.setVisibility("onboarding".equals(page)?View.GONE:View.VISIBLE);
        for(int i=0;i<nav.getChildCount();i++){
            Button tab=(Button)nav.getChildAt(i);boolean active=page.equals(tab.getTag());
            tab.setSelected(active);tab.setTextColor(active?(dark?0xff87d7b8:0xff116350):(dark?Color.LTGRAY:Color.DKGRAY));
        }
        title.setText(response.optString("title", "OpenChat"));
        notice.setText(response.optString("notice", ""));
        notice.setVisibility(notice.length()==0?View.GONE:View.VISIBLE);
        JSONArray items = response.optJSONArray("items");
        if ("chat".equals(next)) items = addDateSeparators(items);
        Map<String, EditText> currentInputs = new HashMap<>();
        Map<String, CheckBox> currentChecks = new HashMap<>();
        reconcile(body, composer, items, false, preserve, reusableInputs, reusableChecks, currentInputs, currentChecks);
        reconcile(composer, composer, items, true, preserve, reusableInputs, reusableChecks, currentInputs, currentChecks);
        inputs.clear(); inputs.putAll(currentInputs);
        checks.clear(); checks.putAll(currentChecks);
        composer.setVisibility(composer.getChildCount() == 0 ? View.GONE : View.VISIBLE);
        if(focusedKey!=null && inputs.containsKey(focusedKey)) {
            EditText edit = inputs.get(focusedKey);
            edit.requestFocus();
            int[] selection = selections.get(focusedKey);
            if (selection != null && selection[0] >= 0 && selection[1] >= 0) {
                int start = Math.min(selection[0], edit.length());
                int end = Math.min(selection[1], edit.length());
                edit.setSelection(start, end);
            }
        }
        if (enterChat) {
            scrollToLatestMessage();
        } else if (anchor != null && anchor.getParent() == body) {
            scroll.post(() -> scroll.scrollTo(0, Math.max(0, anchor.getTop() - anchorOffset)));
        }
    }

    private View firstVisibleMessage() {
        int y = scroll.getScrollY();
        for (int i = 0; i < body.getChildCount(); i++) {
            View child = body.getChildAt(i);
            Object tag = child.getTag();
            if (tag != null && tag.toString().startsWith("message:") && child.getBottom() > y) {
                return child;
            }
        }
        return null;
    }

    private void scrollToLatestMessage() {
        View latest = null;
        for (int i = body.getChildCount() - 1; i >= 0; i--) {
            View child = body.getChildAt(i);
            Object tag = child.getTag();
            if (tag != null && tag.toString().startsWith("message:")) {
                latest = child;
                break;
            }
        }
        if (latest == null) return;
        final View target = latest;
        scroll.post(() -> scroll.scrollTo(0, Math.max(0, target.getBottom() - scroll.getHeight())));
    }

    private JSONArray addDateSeparators(JSONArray source) {
        if (source == null) return null;
        JSONArray out = new JSONArray();
        String lastDay = "";
        for (int i = 0; i < source.length(); i++) {
            JSONObject item = source.optJSONObject(i);
            if (item == null) continue;
            long timestamp = item.optLong("timestamp_ms", 0);
            if ("message".equals(item.optString("type")) && timestamp > 0) {
                String day = formatDate(timestamp);
                if (!day.equals(lastDay)) {
                    JSONObject separator = new JSONObject();
                    try {
                        separator.put("type", "date_separator");
                        separator.put("text", day);
                    } catch (JSONException ignored) { }
                    out.put(separator);
                    lastDay = day;
                }
            }
            out.put(item);
        }
        return out;
    }

    private boolean composerItem(JSONObject item) {
        String type = item.optString("type", "text");
        String action = item.optString("action", "");
        return ("input".equals(type) && "draft".equals(item.optString("key")))
            || "chat.save_draft".equals(action) || "chat.send".equals(action)
            || "chat.confirm_send".equals(action);
    }

    private String itemKey(JSONObject item, int index) {
        String type = item.optString("type", "text");
        if ("input".equals(type) || "check".equals(type)) return type+":"+item.optString("key", index+"");
        if ("copy".equals(type)) return "copy:"+item.optString("key", item.optString("text", "")+index);
        if ("message".equals(type)) return "message:"+item.optString("params", item.optString("text", ""));
        if ("button".equals(type) || "scan".equals(type)) return type+":"+item.optString("action", "")+":"+item.optString("params", "");
        return type+":"+item.optString("text", "")+":"+item.optLong("timestamp_ms", 0);
    }

    private void reconcile(LinearLayout target, LinearLayout composerTarget, JSONArray items, boolean onlyComposer, boolean reuseExisting,
                           Map<String, EditText> reusableInputs, Map<String, CheckBox> reusableChecks,
                           Map<String, EditText> currentInputs, Map<String, CheckBox> currentChecks) {
        Map<String, View> old = new HashMap<>();
        for (int i = 0; i < target.getChildCount(); i++) {
            Object tag = target.getChildAt(i).getTag();
            if (tag != null) old.put(tag.toString(), target.getChildAt(i));
            else { target.removeViewAt(i); i--; }
        }
        int desiredIndex = 0;
        if (items != null) for (int i = 0; i < items.length(); i++) {
            JSONObject item = items.optJSONObject(i);
            if (item == null || composerItem(item) != onlyComposer) continue;
            String key = itemKey(item, i);
            View existing = reuseExisting ? old.remove(key) : null;
            View view = buildItem(item, existing, reusableInputs, reusableChecks, currentInputs, currentChecks);
            view.setTag(key);
            if (view != existing) {
                if (existing != null) target.removeView(existing);
                target.addView(view, Math.min(desiredIndex, target.getChildCount()));
            } else if (!(view instanceof EditText)) {
                int currentIndex = target.indexOfChild(view);
                if (currentIndex >= 0 && currentIndex != desiredIndex) {
                    target.removeViewAt(currentIndex);
                    int insertIndex = desiredIndex - (currentIndex < desiredIndex ? 1 : 0);
                    target.addView(view, Math.min(Math.max(0, insertIndex), target.getChildCount()));
                }
            }
            if (target == composerTarget) {
                if ("input".equals(item.optString("type")))
                    view.setLayoutParams(new LinearLayout.LayoutParams(0, -2, 1f));
                else view.setLayoutParams(new LinearLayout.LayoutParams(-2, -2));
            }
            desiredIndex++;
        }
        for (View stale : old.values()) target.removeView(stale);
    }

    private View buildItem(JSONObject item, View existing, Map<String, EditText> reusableInputs,
                           Map<String, CheckBox> reusableChecks, Map<String, EditText> currentInputs,
                           Map<String, CheckBox> currentChecks) {
        String type = item.optString("type", "text");
        if ("notification_access".equals(type)){
            Button settings=new Button(this);settings.setAllCaps(false);settings.setText(item.optString("text"));settings.setMinHeight(dp(48));
            settings.setOnClickListener(v->startActivity(new Intent(android.provider.Settings.ACTION_APP_NOTIFICATION_SETTINGS)
                .putExtra(android.provider.Settings.EXTRA_APP_PACKAGE,getPackageName())));return settings;
        } else if ("message".equals(type)){
            if (existing instanceof LinearLayout && ((LinearLayout) existing).getChildCount() >= 2) {
                LinearLayout row = (LinearLayout) existing;
                LinearLayout bubble = null;
                TextView avatar = null;
                for (int i = 0; i < row.getChildCount(); i++) {
                    View child = row.getChildAt(i);
                    if (child instanceof LinearLayout) bubble = (LinearLayout) child;
                    else if (child instanceof TextView) avatar = (TextView) child;
                }
                if (bubble != null && avatar != null && bubble.getChildCount() >= 2) {
                    String bodyText = item.optString("text", "");
                    TextView msg = (TextView) bubble.getChildAt(0);
                    TextView detail = (TextView) bubble.getChildAt(1);
                    String sub = item.optString("detail");
                    long timestamp = item.optLong("timestamp_ms", 0);
                    if (timestamp > 0) sub = chatTime(timestamp)+(sub.isEmpty()?"":" · "+sub);
                    msg.setText(bodyText); detail.setText(sub);
                    avatar.setText(item.optString("avatar_text", "成"));
                    bindMessageActions(bubble,item,bodyText,sub);
                    return row;
                }
            }
            LinearLayout row=new LinearLayout(this);boolean mine=item.optBoolean("mine");
            row.setOrientation(LinearLayout.HORIZONTAL);
            row.setGravity(mine?Gravity.END:Gravity.START);
            LinearLayout bubble=new LinearLayout(this);bubble.setOrientation(LinearLayout.VERTICAL);
            bubble.setPadding(dp(12),dp(8),dp(12),dp(8));
            android.graphics.drawable.GradientDrawable bg=new android.graphics.drawable.GradientDrawable();
            bg.setCornerRadius(dp(8));
            bg.setColor(mine ? (dark ? 0xff214c40 : 0xffd7f2e4) : (dark ? 0xff27312e : Color.WHITE));
            bg.setStroke(dp(1), dark ? 0xff41514b : 0xffd6dfda);
            bubble.setBackground(bg);
            String bodyText = item.optString("text", "");
            int maxContent=Math.max(dp(60),getResources().getDisplayMetrics().widthPixels-dp(116));
            TextView msg=label(bodyText,17);msg.setMaxWidth(maxContent);
            msg.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            bubble.addView(msg);
            String sub=item.optString("detail");long timestamp=item.optLong("timestamp_ms",0);
            if(timestamp>0)sub=chatTime(timestamp)+(sub.isEmpty()?"":" · "+sub);
            TextView detail=label(sub,14);detail.setMaxWidth(maxContent);
            detail.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);bubble.addView(detail);
            bindMessageActions(bubble,item,bodyText,sub);
            TextView avatar = label(item.optString("avatar_text", "成"), 14);
            avatar.setGravity(Gravity.CENTER);
            avatar.setTextColor(Color.WHITE);
            avatar.setImportantForAccessibility(View.IMPORTANT_FOR_ACCESSIBILITY_NO);
            avatar.setBackground(circleBackground(mine ? (dark ? 0xff3b806c : 0xff2f8c72) : (dark ? 0xff586b64 : 0xff71877d)));
            LinearLayout.LayoutParams avatarParams = new LinearLayout.LayoutParams(dp(36), dp(36));
            avatarParams.gravity = Gravity.CENTER_VERTICAL;
            if (mine) {
                avatarParams.leftMargin = dp(6);
                row.addView(bubble);
                row.addView(avatar, avatarParams);
            } else {
                avatarParams.rightMargin = dp(6);
                row.addView(avatar, avatarParams);
                row.addView(bubble);
            }
            row.setPadding(0,dp(3),0,dp(3));return row;
        } else if ("date_separator".equals(type)) {
            if (existing instanceof TextView) {
                ((TextView) existing).setText(item.optString("text", ""));
                return existing;
            }
            TextView v = label(item.optString("text", ""), 14);
            v.setGravity(Gravity.CENTER);
            v.setTextColor(dark ? 0xffb6cec5 : 0xff62756c);
            v.setPadding(0, dp(10), 0, dp(6));
            v.setLayoutParams(new LinearLayout.LayoutParams(-1, -2));
            return v;
        } else if ("text".equals(type)) {
            if (existing instanceof TextView) {
                String oldValue = item.optString("text", "");
                long oldTimestamp = item.optLong("timestamp_ms", 0);
                if (oldTimestamp > 0) oldValue += "：" + formatTimestamp(oldTimestamp);
                ((TextView) existing).setText(oldValue);
                return existing;
            }
            String value = item.optString("text", "");
            long timestamp = item.optLong("timestamp_ms", 0);
            if (timestamp > 0) value += "：" + formatTimestamp(timestamp);
            TextView v = label(value, 16);
            v.setPadding(0, dp(6), 0, dp(6));
            v.setLayoutParams(new LinearLayout.LayoutParams(-1, -2));return v;
        } else if ("button".equals(type) || "scan".equals(type)) {
            Button b = new Button(this);
            b.setText(item.optString("text", type));
            b.setAllCaps(false);
            b.setMinHeight(dp(48));
            b.setOnClickListener(v -> {
                if ("scan".equals(type)) {
                    String key = item.optString("key", "invite_code");
                    QrHardware.scan(this, code -> {
                        EditText edit = inputs.get(key);
                        if (edit != null) edit.setText(code);
                    });
                    return;
                }
                if(item.has("confirm")){
                    new android.app.AlertDialog.Builder(this).setMessage(item.optString("confirm"))
                        .setNegativeButton("取消",null).setPositiveButton("确认",(d,w)->submit(item)).show();
                } else submit(item);
            });
            b.setLayoutParams(new LinearLayout.LayoutParams(-1, -2));return b;
        } else if ("input".equals(type)) {
            String key = item.optString("key", "input_" + inputs.size());
            EditText edit = existing instanceof EditText ? (EditText) existing : reusableInputs.remove(key);
            boolean reused = edit != null;
            if (!reused) edit = new EditText(this);
            edit.setHint(item.optString("label", key));
            boolean multiline = item.optBoolean("multiline", false);
            if (!reused) {
                edit.setSingleLine(!multiline);
                if (item.optBoolean("secret", false)) edit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_VARIATION_PASSWORD);
                else edit.setInputType(InputType.TYPE_CLASS_TEXT | InputType.TYPE_TEXT_FLAG_CAP_SENTENCES | (multiline ? InputType.TYPE_TEXT_FLAG_MULTI_LINE : 0));
                edit.setSaveEnabled(false);
                edit.setText(item.optString("value", ""));
            }
            if (!reused && item.optBoolean("sensitive", false)) {
                edit.setInputType(edit.getInputType() | InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS);
                edit.setImeOptions(edit.getImeOptions() | EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING);
            }
            if (multiline && !reused) {
                edit.setSingleLine(false);
                edit.setMinLines(item.optInt("min_lines", 3));
                edit.setMaxLines(item.optInt("max_lines", 5));
                edit.setGravity(Gravity.TOP | Gravity.START);
                edit.setHorizontallyScrolling(false);
                edit.setImeOptions(edit.getImeOptions() | EditorInfo.IME_ACTION_NONE);
            }
            if (!reused) edit.setSelection(edit.length());
            currentInputs.put(key, edit);
            return edit;
        } else if ("check".equals(type)) {
            String key = item.optString("key", "check_" + checks.size());
            CheckBox check = existing instanceof CheckBox ? (CheckBox) existing : reusableChecks.remove(key);
            boolean reused = check != null;
            if (!reused) check = new CheckBox(this);
            check.setText(item.optString("text", key));
            if (!reused) check.setChecked(item.optBoolean("checked", false));
            check.setSaveEnabled(false);
            currentChecks.put(key, check);
            return check;
        } else if ("copy".equals(type)) {
            Button copy = new Button(this);
            String copyLabel = item.optString("text", "复制");
            copy.setText(copyLabel);
            copy.setAllCaps(false);
            copy.setContentDescription("复制"+copyLabel.replace("（手动复制）", ""));
            copy.setMinHeight(dp(48));
            copy.setOnClickListener(v -> copyText(item.optString("value", "")));
            copy.setLayoutParams(new LinearLayout.LayoutParams(-1, -2));return copy;
        } else if ("qr".equals(type)) {
            View qr = QrHardware.image(this, item.optString("value", ""));
            qr.setLayoutParams(new LinearLayout.LayoutParams(-1, -2));return qr;
        }
        return new TextView(this);
    }

    private JSONObject collectValues() {
        JSONObject result = new JSONObject();
        try {
            for (Map.Entry<String, EditText> e : inputs.entrySet()) result.put(e.getKey(), e.getValue().getText().toString());
            for (Map.Entry<String, CheckBox> e : checks.entrySet()) result.put(e.getKey(), e.getValue().isChecked());
        } catch (JSONException ignored) {
            // JSONObject.put only fails for a malformed key, which UI keys cannot be.
        }
        return result;
    }

    private void submit(JSONObject item){
        if(actionPending || handle==0L)return;
        actionPending=true;
        JSONObject values=collectValues();
        JSONObject params=item.optJSONObject("params");
        if(params!=null)merge(values,params);
        sendEvent(item.optString("action"),values);
    }

    private static JSONObject objectOf(String key, String value) {
        JSONObject o = new JSONObject();
        try { o.put(key, value); } catch (JSONException ignored) { }
        return o;
    }

    private static JSONObject copy(JSONObject source) throws JSONException {
        JSONObject out = new JSONObject();
        Iterator<String> keys = source.keys();
        while (keys.hasNext()) {
            String key = keys.next();
            out.put(key, source.get(key));
        }
        return out;
    }

    private static void merge(JSONObject target, JSONObject source) {
        try {
            Iterator<String> keys = source.keys();
            while (keys.hasNext()) {
                String key = keys.next();
                target.put(key, source.get(key));
            }
        } catch (JSONException ignored) { }
    }

    private void copyText(String value) {
        ClipboardManager cm = (ClipboardManager) getSystemService(CLIPBOARD_SERVICE);
        if (cm != null) {
            ClipData clip=ClipData.newPlainText("OpenChat",value);
            android.os.PersistableBundle extras=new android.os.PersistableBundle();
            extras.putBoolean("android.content.extra.IS_SENSITIVE",true);
            clip.getDescription().setExtras(extras);cm.setPrimaryClip(clip);
            android.widget.Toast.makeText(this, "已复制到剪贴板", android.widget.Toast.LENGTH_SHORT).show();
        }
    }

    private void bindMessageActions(View bubble,JSONObject item,String body,String detail) {
        bubble.setFocusable(true);
        bubble.setContentDescription("消息："+body+(detail.isEmpty()?"":"；"+detail)+"；点按查看投递详情，长按复制正文");
        bubble.setOnClickListener(v -> submit(item));
        bubble.setOnLongClickListener(v -> {copyText(item.optString("copy_text",body));return true;});
    }

    private String chatTime(long timestamp) {
        return android.text.format.DateFormat.getTimeFormat(this).format(new java.util.Date(timestamp));
    }

    private String formatTimestamp(long timestamp) {
        return java.text.DateFormat.getDateTimeInstance(
                java.text.DateFormat.MEDIUM,
                java.text.DateFormat.SHORT,
                Locale.getDefault()).format(new java.util.Date(timestamp));
    }

    private String formatDate(long timestamp) {
        return java.text.DateFormat.getDateInstance(
                java.text.DateFormat.MEDIUM, Locale.getDefault()).format(new java.util.Date(timestamp));
    }

    private android.graphics.drawable.Drawable circleBackground(int color) {
        android.graphics.drawable.GradientDrawable drawable = new android.graphics.drawable.GradientDrawable();
        drawable.setShape(android.graphics.drawable.GradientDrawable.OVAL);
        drawable.setColor(color);
        return drawable;
    }

    private void showError(String text) {
        main.post(() -> {
            if (!destroyed) {
                title.setText("OpenChat");
                root.setVisibility(View.VISIBLE);
                notice.setVisibility(View.VISIBLE);
                notice.setText(text);
            }
        });
    }

    private void scheduleRefresh() {
        if (refreshScheduled || destroyed) return;
        refreshScheduled = true;
        main.postDelayed(() -> {
            refreshScheduled = false;
            if (!destroyed && foreground && !authPrompt && handle != 0L) {
                if(!refreshing){refreshing=true;sendEvent("refresh",new JSONObject());}
                scheduleRefresh();
            }
        }, REFRESH_MS);
    }

    private void createNotificationChannel() {
        if (Build.VERSION.SDK_INT < 26) return;
        NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (manager == null) return;
        NotificationChannel channel = new NotificationChannel(CHANNEL_ID, "OpenChat 新消息提醒", NotificationManager.IMPORTANCE_DEFAULT);
        channel.setDescription("OpenChat 本地加密消息到达提醒（隐藏正文）");
        channel.setLockscreenVisibility(android.app.Notification.VISIBILITY_PRIVATE);
        manager.createNotificationChannel(channel);
    }

    private void showPrivateNotification() {
        NotificationManager manager = (NotificationManager) getSystemService(NOTIFICATION_SERVICE);
        if (manager == null || (Build.VERSION.SDK_INT >= 33 && checkSelfPermission("android.permission.POST_NOTIFICATIONS") != android.content.pm.PackageManager.PERMISSION_GRANTED)) return;
        Intent launch = new Intent(this, MainActivity.class).addFlags(Intent.FLAG_ACTIVITY_SINGLE_TOP | Intent.FLAG_ACTIVITY_CLEAR_TOP);
        PendingIntent pending = PendingIntent.getActivity(this, 0, launch, PendingIntent.FLAG_UPDATE_CURRENT | PendingIntent.FLAG_IMMUTABLE);
        android.app.Notification.Builder builder = Build.VERSION.SDK_INT >= 26
                ? new android.app.Notification.Builder(this, CHANNEL_ID)
                : new android.app.Notification.Builder(this);
        builder.setSmallIcon(android.R.drawable.ic_dialog_info)
                .setContentTitle("OpenChat")
                .setContentText("收到新消息")
                .setVisibility(android.app.Notification.VISIBILITY_PRIVATE)
                .setContentIntent(pending)
                .setAutoCancel(true);
        manager.notify(1001, builder.build());
    }

    private int dp(int value) {
        return Math.round(value * getResources().getDisplayMetrics().density);
    }
}
