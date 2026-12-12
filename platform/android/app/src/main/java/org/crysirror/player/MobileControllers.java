// SPDX-License-Identifier: MPL-2.0
package org.crysirror.player;
import android.app.Dialog;
import android.hardware.input.InputManager;
import android.os.Handler;
import android.os.Looper;
import android.view.*;
import android.widget.*;
import org.json.*;
import java.util.*;

/** Activity-owned native input listener; all calls and UI updates use the main thread. */
final class MobileControllers implements InputManager.InputDeviceListener {
    private final MainActivity activity;
    private final InputManager manager;
    private final Handler main = new Handler(Looper.getMainLooper());
    private final Map<Integer,float[]> samples = new TreeMap<>();
    private long keys;
    private final Set<Integer> heldKeys=new HashSet<>();
    private Dialog dialog;
    private TextView live, status;
    private LinearLayout mappings;
    private Spinner devices, slots;
    private boolean refreshing, active;
    private String layoutKey = "";
    private String error = "";
    private JSONObject view = new JSONObject();
    MobileControllers(MainActivity activity) {
        this.activity=activity; manager=activity.getSystemService(InputManager.class);
        request("poll");
    }
    JSONObject request(String kind, Object... fields) {
        JSONObject q=MainActivity.object("op","mobile_input","kind",kind,"path",new java.io.File(activity.getFilesDir(),"input-profiles.json").getAbsolutePath());
        try {for(int i=0;i<fields.length;i+=2)q.put((String)fields[i],fields[i+1]);} catch(JSONException e){throw new IllegalArgumentException(e);}
        JSONObject result=activity.mobileCommand(q);
        if(result.has("error")) { error=result.optString("error"); if(status!=null)status.setText(result.optString("error")); activity.inputError(result.optString("error")); }
        else if (!kind.equals("trackpad")) {view=result;if(!Arrays.asList("poll","sample","keys","pointer").contains(kind))error="";}
        return result;
    }
    boolean visible() { return dialog!=null; }
    void resume() {
        active=true; manager.registerInputDeviceListener(this,main);
        Set<Integer> present=new HashSet<>(); for(int id:InputDevice.getDeviceIds()) {present.add(id);onInputDeviceAdded(id);}
        for(int id:new ArrayList<>(samples.keySet()))if(!present.contains(id))onInputDeviceRemoved(id);
        request("reset");
    }
    void pause() { active=false; manager.unregisterInputDeviceListener(this); request("reset"); }
    void destroy() {
        pause(); if(dialog!=null)dialog.dismiss();
        for(int id:new ArrayList<>(samples.keySet()))onInputDeviceRemoved(id);
    }
    private boolean controller(InputDevice device) {
        return device!=null && (device.supportsSource(InputDevice.SOURCE_GAMEPAD)||device.supportsSource(InputDevice.SOURCE_JOYSTICK));
    }
    @Override public void onInputDeviceAdded(int id) {
        InputDevice d=InputDevice.getDevice(id); if(!controller(d)||samples.containsKey(id))return;
        // Vendor/product describe a model, never a serial; shared profile slots separate identical pads.
        String model="android:"+d.getVendorId()+":"+d.getProductId()+":"+Integer.toHexString(d.getName().hashCode());
        JSONObject r=request("connect","id",id,"name",d.getName(),"model",model);
        if(!r.has("error"))samples.put(id,new float[25]);
        refresh();
    }
    @Override public void onInputDeviceRemoved(int id) {if(samples.remove(id)!=null)request("disconnect","id",id);refresh();}
    @Override public void onInputDeviceChanged(int id) {onInputDeviceRemoved(id);onInputDeviceAdded(id);}
    private void send(int id) {JSONArray values=new JSONArray();for(float v:samples.get(id))values.put((Object)Float.valueOf(v));request("sample","id",id,"values",values);}
    boolean key(KeyEvent e) {
        if(!active)return false;
        InputDevice d=e.getDevice(); int id=e.getDeviceId(); boolean pressed=e.getAction()==KeyEvent.ACTION_DOWN;
        if(e.getAction()!=KeyEvent.ACTION_DOWN && e.getAction()!=KeyEvent.ACTION_UP)return false;
        if(controller(d)) {
            onInputDeviceAdded(id); float[] s=samples.get(id); if(s==null)return true;
            int button=button(e.getKeyCode()); if(button<0)return false;
            if(e.getRepeatCount()!=0)return true;
            // Analog trigger is authoritative when present: avoid duplicate digital edges.
            if(button==6 && triggerAxis(d,true)>=0 || button==7 && triggerAxis(d,false)>=0)return true;
            s[button]=pressed?1:0;
            if(button==6||button==7)s[21+button-6]=s[button];
            send(id); return true;
        }
        long mask=activity.keyMask(e.getKeyCode());
        if(mask==0 || (!visible() && (!activity.isPlaying() || activity.isTextEditing())))return false;
        if(pressed)heldKeys.add(e.getKeyCode());else heldKeys.remove(e.getKeyCode());
        keys=0;for(int code:heldKeys)keys|=activity.keyMask(code);
        request("keys","down",Long.toUnsignedString(keys));return true;
    }
    static int button(int key) {
        switch(key) {
        case KeyEvent.KEYCODE_BUTTON_A:return 0;case KeyEvent.KEYCODE_BUTTON_B:return 1;
        case KeyEvent.KEYCODE_BUTTON_X:return 2;case KeyEvent.KEYCODE_BUTTON_Y:return 3;
        case KeyEvent.KEYCODE_BUTTON_L1:return 4;case KeyEvent.KEYCODE_BUTTON_R1:return 5;
        case KeyEvent.KEYCODE_BUTTON_L2:return 6;case KeyEvent.KEYCODE_BUTTON_R2:return 7;
        case KeyEvent.KEYCODE_BUTTON_SELECT:return 8;case KeyEvent.KEYCODE_BUTTON_START:return 9;
        case KeyEvent.KEYCODE_BUTTON_MODE:return 10;case KeyEvent.KEYCODE_BUTTON_THUMBL:return 11;case KeyEvent.KEYCODE_BUTTON_THUMBR:return 12;
        case KeyEvent.KEYCODE_DPAD_UP:return 13;case KeyEvent.KEYCODE_DPAD_DOWN:return 14;case KeyEvent.KEYCODE_DPAD_LEFT:return 15;case KeyEvent.KEYCODE_DPAD_RIGHT:return 16;
        default:return -1;
        }
    }
    private int triggerAxis(InputDevice d,boolean left) {
        for(int a:new int[]{left?MotionEvent.AXIS_LTRIGGER:MotionEvent.AXIS_RTRIGGER,left?MotionEvent.AXIS_BRAKE:MotionEvent.AXIS_GAS})
            if(d.getMotionRange(a,InputDevice.SOURCE_JOYSTICK)!=null)return a;
        return -1;
    }
    private float axis(MotionEvent e,int history,int axis,boolean trigger,boolean invert) {
        InputDevice.MotionRange range=e.getDevice().getMotionRange(axis,e.getSource());if(range==null)return 0;
        float value=history<0?e.getAxisValue(axis):e.getHistoricalAxisValue(axis,history);
        return ControllerMath.axis(value,range.getMin(),range.getMax(),range.getFlat(),trigger,invert);
    }
    boolean motion(MotionEvent e) {
        if(!active || !e.isFromSource(InputDevice.SOURCE_JOYSTICK) || e.getAction()!=MotionEvent.ACTION_MOVE || !controller(e.getDevice()))return false;
        int id=e.getDeviceId();onInputDeviceAdded(id);float[] s=samples.get(id);if(s==null)return true;
        // Preserve history order, including short trigger presses between UI frames.
        for(int h=0;h<=e.getHistorySize();h++) {
            int at=h==e.getHistorySize()?-1:h;
            s[17]=axis(e,at,MotionEvent.AXIS_X,false,false);s[18]=axis(e,at,MotionEvent.AXIS_Y,false,true);
            s[19]=axis(e,at,MotionEvent.AXIS_Z,false,false);s[20]=axis(e,at,MotionEvent.AXIS_RZ,false,true);
            for(int t=0;t<2;t++){int a=triggerAxis(e.getDevice(),t==0);if(a>=0){s[21+t]=axis(e,at,a,true,false);s[6+t]=s[21+t];}}
            s[23]=axis(e,at,MotionEvent.AXIS_HAT_X,false,false);s[24]=axis(e,at,MotionEvent.AXIS_HAT_Y,false,true);
            // Hat axes and D-pad keys remain separate canonical controls; legacy routing combines them.
            send(id);
        }
        return true;
    }
    void show() {
        if(dialog!=null)return;
        activity.prepareInputSettings();request("show");layoutKey="";
        dialog=new Dialog(activity) {
            @Override public boolean dispatchKeyEvent(KeyEvent e) {return key(e)||super.dispatchKeyEvent(e);}
            @Override public boolean dispatchGenericMotionEvent(MotionEvent e){return motion(e)||super.dispatchGenericMotionEvent(e);}
        };
        dialog.setTitle("Controllers and keyboard");
        LinearLayout root=new LinearLayout(activity);root.setOrientation(LinearLayout.VERTICAL);int pad=(int)(16*activity.getResources().getDisplayMetrics().density);root.setPadding(pad,pad,pad,pad);
        activity.button(root,"Done",()->dialog.dismiss());
        ScrollView scroll=new ScrollView(activity);root.addView(scroll);LinearLayout content=new LinearLayout(activity);content.setOrientation(LinearLayout.VERTICAL);scroll.addView(content);
        TextView help=new TextView(activity);help.setText("Connected controllers and hardware keyboard. Tap a mapping, then press a new button or move an axis. Identical models use separate profile slots; choose the same slot after reconnecting. Profiles do not assign players.");content.addView(help);
        devices=new Spinner(activity);content.addView(devices);
        slots=new Spinner(activity);String[] names=new String[16];for(int i=0;i<16;i++)names[i]="Profile slot "+(i+1);slots.setAdapter(new ArrayAdapter<>(activity,android.R.layout.simple_spinner_dropdown_item,names));content.addView(slots);
        devices.setOnItemSelectedListener(selection(index->{if(index!=view.optInt("selected")){request("select","index",index);layoutKey="";refresh();}}));
        slots.setOnItemSelectedListener(selection(index->{if(index!=view.optInt("slot")){request("slot","index",index);layoutKey="";refresh();}}));
        status=new TextView(activity);content.addView(status);live=new TextView(activity);content.addView(live);
        activity.button(content,"Cancel capture / conflict",()->{request("cancel");refresh();});
        activity.button(content,"Swap conflicting controls",()->{request("swap");refresh();});
        activity.button(content,"Restore selected defaults",()->{request("defaults");layoutKey="";refresh();});
        mappings=new LinearLayout(activity);mappings.setOrientation(LinearLayout.VERTICAL);content.addView(mappings);
        dialog.setContentView(root);dialog.setOnDismissListener(d->{dialog=null;main.removeCallbacks(update);request("close");activity.finishInputSettings();status=null;});
        dialog.show();dialog.getWindow().setLayout(-1,-1);refresh();main.post(update);
    }
    private AdapterView.OnItemSelectedListener selection(java.util.function.IntConsumer action) {
        return new AdapterView.OnItemSelectedListener(){public void onNothingSelected(AdapterView<?> p){}public void onItemSelected(AdapterView<?> p,View v,int i,long id){if(!refreshing)action.accept(i);}};
    }
    private final Runnable update=new Runnable(){public void run(){if(dialog==null)return;request("poll");refresh();main.postDelayed(this,100);}};
    private void refresh() {
        if(dialog==null || mappings==null)return;
        refreshing=true;
        JSONArray ds=view.optJSONArray("devices"), actions=view.optJSONArray("actions");
        if(ds!=null && actions!=null) {
            String signature=ds.toString()+view.optInt("selected")+view.optInt("slot")+actions.toString();
            if(!signature.equals(layoutKey)) {
                layoutKey=signature;List<String> labels=new ArrayList<>();for(int i=0;i<ds.length();i++)labels.add(ds.optString(i));
                devices.setAdapter(new ArrayAdapter<>(activity,android.R.layout.simple_spinner_dropdown_item,labels));devices.setSelection(view.optInt("selected"));
                slots.setEnabled(view.optInt("selected")!=0);slots.setSelection(view.optInt("slot"));mappings.removeAllViews();
                for(int i=0;i<actions.length();i++){JSONObject row=actions.optJSONObject(i);String action=row.optString("action");JSONObject binding=row.optJSONObject("binding");
                    activity.button(mappings,action.replace('_',' ')+" ← "+binding.optString("button",binding.optString("axis",binding.optString("key"))).replace('_',' '),()->{request("capture","action",action);refresh();});}
            }
        }
        status.setText(error.isEmpty()?view.optString("status"):error);
        StringBuilder text=new StringBuilder(view.optString("live"));JSONArray axes=view.optJSONArray("axes");String[] names={"Left X","Left Y","Right X","Right Y","Left trigger","Right trigger","D-pad X","D-pad Y"};
        if(axes!=null && view.optInt("selected")!=0)for(int i=0;i<8;i++)text.append(String.format(java.util.Locale.ROOT,"\n%s: %+.2f",names[i],axes.optDouble(i)));
        live.setText(text);refreshing=false;
    }
}
