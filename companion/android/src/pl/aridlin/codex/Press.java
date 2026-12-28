package pl.aridlin.codex;

import android.content.Context;
import android.graphics.*;
import android.graphics.drawable.Drawable;
import android.view.*;
import android.widget.*;

/** Cut steel corners and two ink print screens. All dimensions in dp. */
final class Press {
    static final int PAPER=0xff031c10, CARD=0xff092c1a, RIM=0xff216c41, GREEN=0xff86ee76,
            INK=0xfff4f1d9, MUTE=0xffa7c7a6, ALERT=0xffffaf64;
    final Context ctx;
    final float scale;
    Press(Context context){ctx=context;scale=ctx.getResources().getDisplayMetrics().density;}
    int d(int n){return Math.round(n*scale);}
    LinearLayout box(boolean horizontal) {
        LinearLayout l=new LinearLayout(ctx);
        l.setOrientation(horizontal?LinearLayout.HORIZONTAL:LinearLayout.VERTICAL);
        if(horizontal) l.setGravity(Gravity.CENTER_VERTICAL);
        return l;
    }
    void pad(View v,int x,int y){v.setPadding(d(x),d(y),d(x),d(y));}
    void add(LinearLayout parent,View v) {
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(-1,-2);
        lp.bottomMargin=d(9);
        parent.addView(v,lp);
    }
    void fill(LinearLayout parent,View v) {
        LinearLayout.LayoutParams lp=new LinearLayout.LayoutParams(0,-2,1);
        if(parent.getChildCount()>0) lp.leftMargin=d(6);
        parent.addView(v,lp);
    }
    TextView label(String name,int size,int color){
        TextView t=new TextView(ctx);
        t.setText(name);t.setTextColor(color);t.setTextSize(size);
        t.setTypeface(Typeface.MONOSPACE,Typeface.BOLD);
        t.setIncludeFontPadding(false);
        return t;
    }
    TextView key(String name,boolean primary,Runnable action){
        TextView t=label(name,14,primary?PAPER:GREEN);
        t.setGravity(Gravity.CENTER);
        t.setMinHeight(d(46));pad(t,11,8);
        t.setBackground(new Plate(primary,false));
        t.setFocusable(true);
        t.setOnClickListener(v->action.run());
        t.setAccessibilityDelegate(new View.AccessibilityDelegate(){
            @Override public void onInitializeAccessibilityNodeInfo(View v,android.view.accessibility.AccessibilityNodeInfo node){
                super.onInitializeAccessibilityNodeInfo(v,node);node.setClassName("android.widget.Button");
            }
        });
        return t;
    }
    EditText input(String hint){
        EditText t=new EditText(ctx);
        t.setTextColor(INK);t.setHintTextColor(MUTE);t.setHint(hint);
        t.setTextSize(16);t.setTypeface(Typeface.MONOSPACE);t.setMaxLines(5);
        t.setBackground(new Plate(false,false));pad(t,13,13);
        t.setSaveEnabled(false);
        return t;
    }
    final class Plate extends Drawable {
        final boolean primary,hero;
        final Paint paint=new Paint(Paint.ANTI_ALIAS_FLAG);
        final Path path=new Path();
        Plate(boolean primary,boolean hero){this.primary=primary;this.hero=hero;}
        public boolean isStateful(){return true;}
        protected boolean onStateChange(int[] states){invalidateSelf();return true;}
        public void draw(Canvas c){
            Rect r=getBounds();
            boolean hot=false;
            for(int state:getState())if(state==android.R.attr.state_pressed || state==android.R.attr.state_focused)hot=true;
            c.save();c.translate(r.left,r.top);c.scale(scale,scale);
            float w=r.width()/scale,h=r.height()/scale,b=hero?18:9;
            path.rewind();path.moveTo(0,0);path.lineTo(w-b,0);path.lineTo(w,b);
            path.lineTo(w,h);path.lineTo(b,h);path.lineTo(0,h-b);path.close();
            c.clipPath(path);
            c.drawColor(primary?(hot?INK:GREEN):(hot?0xff104528:CARD));
            paint.setStyle(Paint.Style.FILL);
            paint.setColor(primary?PAPER:GREEN);
            float start=hero?w*.48f:w-42;
            for(float y=0;y<h;y+=3){
                for(float x=start;x<w;x+=3){
                    double depth=(x-start)/(w-start);
                    int stripe=(int)((x+y*.75)/12)%3;
                    paint.setAlpha((int)((hero?190:47)*depth*(stripe==1?1:.48)));
                    float size=(float)(depth*2.7+.35);
                    c.drawRect(x,y,x+size,y+size,paint);
                }
            }
            paint.setColor(primary?PAPER:GREEN);
            paint.setAlpha(hero?165:100);
            c.drawRect(0,0,3,hero?h:13,paint);
            c.drawRect(10,h-2,Math.min(w-6,43),h,paint);
            if(hero){
                for(int i=0;i<3;i++){
                    paint.setStrokeWidth(10);paint.setAlpha(215-i*45);
                    c.drawLine(w-58+i*19,0,w-110+i*19,h,paint);
                }
            }
            paint.setColor(primary?GREEN:(hot?GREEN:RIM));paint.setStyle(Paint.Style.STROKE);
            paint.setStrokeWidth(2);c.drawPath(path,paint);c.restore();
        }
        public void setAlpha(int a){ }
        public void setColorFilter(ColorFilter f){ }
        @SuppressWarnings("deprecation")
        public int getOpacity(){return PixelFormat.TRANSLUCENT;}
    }
}
