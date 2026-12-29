package pl.aridlin.codex;

import android.app.*;
import android.graphics.*;
import android.os.Build;
import android.view.*;
import android.widget.*;
import org.json.*;
import static pl.aridlin.codex.Press.*;

/** A local edit of the currently displayed laptop budget. Both limits are
 * committed in one action against the snapshot, never by dragging alone. */
final class Limits {
    private final Main owner;
    private final Press ui;
    private final Dialog dialog;
    private final LinearLayout body;
    private final TextView notice,apply,reload;
    private TextView caption;
    private EditText tokens;
    private JSONObject snapshot,latest,window;
    private int floor;
    private final String page,session=java.util.UUID.randomUUID().toString();

    static JSONObject reading(JSONArray rows,JSONObject reserve){
        if(rows==null)return null;
        if(reserve==null)return rows.optJSONObject(0);
        for(int i=0;i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);
            if(row.optLong("key")==reserve.optLong("window"))return row;
        }
        return null;
    }
    @SuppressWarnings("deprecation") // Android 10 needs the legacy keyboard resize flag.
    Limits(Main owner,Press ui,JSONObject state){
        this.owner=owner;this.ui=ui;page=owner.selected;
        dialog=new Dialog(owner,android.R.style.Theme_Material_NoActionBar);
        LinearLayout root=ui.box(false);root.setBackgroundColor(PAPER);
        root.setOnApplyWindowInsetsListener((v,ins)->{
            if(Build.VERSION.SDK_INT>=30){
                Insets a=ins.getInsets(WindowInsets.Type.systemBars()|WindowInsets.Type.displayCutout()|WindowInsets.Type.ime());
                v.setPadding(a.left+ui.d(12),a.top+ui.d(12),a.right+ui.d(12),a.bottom+ui.d(12));
            }else ui.pad(v,12,12);
            return ins;
        });
        LinearLayout heading=ui.box(true);
        ui.fill(heading,ui.label("///  CHAT BUDGET",17,GREEN));
        reload=ui.key("RELOAD",false,()->{if(latest!=null)load(latest);});
        heading.addView(reload);
        heading.addView(ui.key("CLOSE",false,this::close));
        ui.add(root,heading);
        notice=ui.label("",14,ALERT);ui.add(root,notice);
        ScrollView scroll=new ScrollView(owner);
        body=ui.box(false);scroll.addView(body);root.addView(scroll,new LinearLayout.LayoutParams(-1,0,1));
        apply=ui.key("APPLY LIMITS",true,this::save);ui.add(root,apply);
        dialog.setContentView(root);
        dialog.setOnDismissListener(d->owner.closeLimits(this));
        if(Build.VERSION.SDK_INT<30)dialog.getWindow().setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE);
        load(state);
        dialog.show();
    }
    boolean matches(JSONObject request){return session.equals(request.optString("session"));}
    void close(){dialog.dismiss();}
    void changed(JSONObject data){
        latest=data;
        boolean stale=data==null || !snapshot.toString().equals(data.toString());
        boolean editable=!stale && data.optBoolean("editable");
        apply.setEnabled(editable);apply.setAlpha(editable?1f:.4f);
        reload.setVisibility(stale && data!=null?View.VISIBLE:View.GONE);
        notice.setVisibility(editable && !data.optBoolean("blocked")?View.GONE:View.VISIBLE);
        notice.setText(data==null?"Chat closed on the laptop.":stale?"Usage or task changed. Reload before applying.":
            !editable?(data.optBoolean("wrapping")?"Wrapping up on the laptop.":"Wait for the task or close laptop settings."):
            reason(data));
    }
    private static String reason(JSONObject state){
        boolean cap=state.optLong("cap")>0 && state.optLong("used")>=state.optLong("cap");
        JSONObject reserve=state.optJSONObject("reserve");
        if(reserve==null)return "Chat token cap reached.";
        JSONObject row=reading(state.optJSONArray("windows"),reserve);
        if(row==null)return cap?"Token cap reached. No allowance reading.":"Waiting for an allowance reading.";
        if(row.optInt("left")<=reserve.optInt("left"))
            return cap?"Stopper and token cap reached.":"Stopper reached. Lower it or clear it to continue.";
        return "Chat token cap reached.";
    }
    private void load(JSONObject state){
        snapshot=state;
        JSONObject reserve=state.optJSONObject("reserve");
        JSONArray rows=state.optJSONArray("windows");
        floor=reserve==null?0:reserve.optInt("left");
        window=reading(rows,reserve);
        body.removeAllViews();
        TextView hero=ui.label("",29,PAPER);
        hero.setBackground(ui.new Plate(true,true));ui.pad(hero,14,18);ui.add(body,hero);
        LinearLayout choices=ui.box(false);
        for(int i=0;rows!=null && i<rows.length();i++){
            JSONObject row=rows.optJSONObject(i);
            TextView select=ui.key("",false,()->{
                if(window!=row){
                    window=row;
                    renderStopper();
                }
            });
            select.setGravity(Gravity.START|Gravity.CENTER_VERTICAL);
            ui.add(choices,select);
        }
        ui.add(body,choices);
        stopper=ui.box(false);ui.add(body,stopper);
        banner=hero;options=choices;
        renderStopper();
        ui.add(body,ui.label("CHAT TOKEN CAP",14,GREEN));
        tokens=ui.input("No limit");
        tokens.setInputType(android.text.InputType.TYPE_CLASS_NUMBER);
        tokens.setSingleLine(true);
        if(state.optLong("cap")>0)tokens.setText(String.valueOf(state.optLong("cap")));
        ui.add(body,tokens);
        ui.add(body,ui.label(state.optLong("used")+" counted since enabled. Leave blank to clear.",14,MUTE));
        ui.add(body,ui.label("WHEN EITHER LIMIT IS REACHED",14,GREEN));
        String mode=state.optInt("policy")==1?"Ask for a handoff, then stop within 60 seconds.":
            state.optInt("policy")==2?"Finish the current step within 20 seconds.":"Stop immediately.";
        ui.add(body,ui.label(mode+" Set on the laptop.",14,INK));
        ui.add(body,ui.label("Allowance is shared across chats. Limits take effect when the laptop receives usage reports.",14,MUTE));
        changed(state);
    }
    private LinearLayout stopper,options;
    private TextView banner;
    private void renderStopper(){
        stopper.removeAllViews();
        JSONArray rows=snapshot.optJSONArray("windows");
        for(int i=0;i<options.getChildCount();i++){
            JSONObject row=rows.optJSONObject(i);
            TextView select=(TextView)options.getChildAt(i);
            select.setText((row==window?"●  ":"○  ")+row.optString("detail"));
            select.setTextColor(row==window?GREEN:MUTE);
        }
        banner.setText(window==null?"NO READING":window.optInt("left")+"% LEFT");
        ui.add(stopper,ui.label("STOPPER   /   REMAINING",14,GREEN));
        caption=ui.label("",16,INK);
        ui.add(stopper,caption);
        if(window!=null){
            Bar bar=new Bar(window.optInt("left"));
            stopper.addView(bar,new LinearLayout.LayoutParams(-1,ui.d(52)));
            LinearLayout controls=ui.box(true);
            ui.fill(controls,ui.key("− 1",false,()->bar.setProgress(floor-1)));
            ui.fill(controls,ui.key("+ 1",false,()->bar.setProgress(floor+1)));
            ui.fill(controls,ui.key("CLEAR",false,()->bar.setProgress(0)));
            ui.add(stopper,controls);
        }else if(floor>0){
            ui.add(stopper,ui.key("CLEAR STOPPER",false,()->{floor=0;renderStopper();}));
        }
        describe();
    }
    private void describe(){
        int remaining=window==null?0:window.optInt("left");
        caption.setText(floor==0?(window==null?"Waiting for usage data.":"Off · drag to set a reserve"):
            "Keep "+floor+"% · "+(window==null?"Reading unavailable":remaining<=floor?(snapshot.optBoolean("running")?"Stop now":"At limit"):(remaining-floor)+" points to go"));
        caption.setTextColor(floor>0 && remaining<=floor?ALERT:INK);
    }
    private void save(){
        String value=tokens.getText().toString().trim();
        long cap;
        try{
            cap=value.isEmpty()?0:Long.parseLong(value);
            if(cap<0 || cap>100000000)throw new NumberFormatException();
        }catch(NumberFormatException e){
            tokens.setError("Use a whole number up to 100,000,000");return;
        }
        JSONObject old=snapshot.optJSONObject("reserve");
        long key=window!=null?window.optLong("key"):old==null?0:old.optLong("window");
        boolean blocked=floor>0 && (window==null || window.optInt("left")<=floor)
            || cap>0 && snapshot.optLong("used")>=cap;
        JSONObject req=Main.msg("budget","page",page,"expected",snapshot,"session",session,
            "cap",cap,"left",floor,"window",key);
        if(cap==snapshot.optLong("cap") && (old==null?floor==0:
            old.optInt("left")==floor && old.optLong("window")==key)){
            close();return;
        }
        String summary=(floor==0?"No stopper":"Keep "+floor+"%"+(window==null?"":" · "+window.optString("detail")))+
            "\n"+(cap==0?"No token cap":cap+" token cap");
        if(blocked)summary+="\n\n"+(snapshot.optBoolean("running")?"This will stop the running task.":"This will block new turns.");
        new AlertDialog.Builder(owner).setMessage(summary).setPositiveButton("Apply",(d,i)->{
            if(dialog.isShowing() && apply.isEnabled())owner.applyLimits(this,req);
            else Toast.makeText(owner,"Reload to review the latest usage.",Toast.LENGTH_LONG).show();
        }).setNegativeButton("Cancel",null).show();
    }

    /** Keep native dragging, keyboard controls and accessibility range. */
    private final class Bar extends SeekBar {
        private final Paint ink=new Paint(Paint.ANTI_ALIAS_FLAG);
        private final int left;
        Bar(int remaining){
            super(Limits.this.owner);left=remaining;
            setLayoutDirection(LAYOUT_DIRECTION_LTR);
            setMax(100);setThumb(null);setProgressDrawable(null);
            setPadding(ui.d(10),0,ui.d(10),0);
            setContentDescription("Keep this percent of the account allowance");
            setProgress(floor);
            setOnSeekBarChangeListener(new OnSeekBarChangeListener(){
                public void onProgressChanged(SeekBar s,int progress,boolean user){
                    floor=progress;describe();invalidate();
                }
                public void onStartTrackingTouch(SeekBar s){}
                public void onStopTrackingTouch(SeekBar s){}
            });
        }
        @Override protected synchronized void onDraw(Canvas c){
            float x=getPaddingLeft(),unit=(getWidth()-2*x)/100f,y=getHeight()/2f,h=ui.d(10);
            ink.setColor(CARD);c.drawRect(x,y-h,x+100*unit,y+h,ink);
            ink.setColor(GREEN);c.drawRect(x,y-h,x+left*unit,y+h,ink);
            ink.setColor(PAPER);
            for(int i=0;i<left;i+=2)c.drawRect(x+i*unit,y+h*.45f,x+(i+1)*unit,y+h,ink);
            for(int i=0;i<=100;i+=10){
                ink.setColor(i<left?PAPER:MUTE);c.drawCircle(x+i*unit,y,ui.d(2),ink);
            }
            float stop=x+getProgress()*unit;
            ink.setColor(PAPER);c.drawRect(stop-ui.d(5),y-2*h,stop+ui.d(5),y+2*h,ink);
            ink.setColor(getProgress()>0?ALERT:INK);
            c.drawRect(stop-ui.d(3),y-2*h,stop+ui.d(3),y+2*h,ink);
            c.drawRect(stop-ui.d(7),y-2*h,stop+ui.d(7),y-1.6f*h,ink);
        }
    }
}
