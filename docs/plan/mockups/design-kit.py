import re, html

CSS = """
*{box-sizing:border-box}
body{margin:0}
.w{--bg:#111113;--side:#0c0c0e;--raise:#19191c;--pop:#1d1d21;--hover:#1a1a1d;--sel:#222227;--line:#242428;--line2:#303036;
--fg:#ececee;--mut:#a3a3ab;--dim:#85858e;--acc:#7aa5ff;--accbg:#1b2740;--btn:#ececee;--btnfg:#111113;
--red:#ff7b6e;--redbg:#321a18;--amb:#e9b355;--ambbg:#2e2412;--grn:#5fcb94;--grnbg:#13291f;
--k:#8db4ff;--s:#94d3a4;--n:#ecb878;--f:#d8c6ff;
width:1440px;height:900px;display:flex;background:var(--bg);color:var(--fg);font:400 13px/20px Inter,system-ui,sans-serif;overflow:hidden;position:relative;-webkit-font-smoothing:antialiased;font-feature-settings:'cv05','ss03'}
.w.light{--bg:#ffffff;--side:#f7f7f8;--raise:#f6f6f7;--pop:#ffffff;--hover:#f3f3f4;--sel:#ebebed;--line:#e8e8ea;--line2:#d8d8dc;
--fg:#1a1a1d;--mut:#5c5c64;--dim:#6e6e77;--acc:#2d62d3;--accbg:#e6edfc;--btn:#1a1a1d;--btnfg:#ffffff;
--red:#c4382b;--redbg:#fdeceA;--amb:#8f5e00;--ambbg:#fbf0d9;--grn:#1d7a4b;--grnbg:#e2f4ea;--k:#2d62d3;--s:#1d7a4b;--n:#9a5b00;--f:#6c4bb8}
.w button,.w input{font:inherit;color:inherit;background:none;border:0;padding:0;margin:0;text-align:left}
.w svg{width:16px;height:16px;stroke:currentColor;fill:none;stroke-width:1.5;stroke-linecap:round;stroke-linejoin:round;flex:none;display:block}
.m{font-family:'JetBrains Mono',ui-monospace,monospace;font-size:12.5px;font-feature-settings:'calt' 0}
.r{display:flex;align-items:center;gap:8px}.c{display:flex;flex-direction:column}.g{flex:1;min-width:0}
.mut{color:var(--mut)}.dim{color:var(--dim)}.red{color:var(--red)}.amb{color:var(--amb)}.grn{color:var(--grn)}.acc{color:var(--acc)}
.b{font-weight:500}.sm{font-size:12px;line-height:18px}.num{font-variant-numeric:tabular-nums}
.el{white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.side{width:248px;flex:none;background:var(--side);border-right:1px solid var(--line);display:flex;flex-direction:column}
.tl{height:44px;display:flex;align-items:center;gap:8px;padding:0 16px;flex:none}.tl i{width:12px;height:12px;border-radius:6px;background:var(--line2)}
.nav{padding:0 8px;display:flex;flex-direction:column;gap:1px}
.w .ni{height:28px;display:flex;align-items:center;gap:8px;padding:0 8px;border-radius:6px;color:var(--mut);width:100%}
.w .ni.on{background:var(--sel);color:var(--fg)}.w .ni.obj{padding-left:30px;font-size:12.5px}.w .ni .ct{margin-left:auto;font-size:11.5px;color:var(--dim)}
.sec{padding:18px 16px 6px;font-size:12px;color:var(--dim);display:flex;align-items:center;justify-content:space-between}
.dot{width:8px;height:8px;border-radius:4px;flex:none;background:var(--dim)}.dot.p{background:var(--red)}.dot.s{background:var(--amb)}.dot.d{background:var(--grn)}
.w svg.lg{stroke:none;fill:currentColor}.lg.pg{color:#6b9bd1}.lg.mg{color:#4fb761}.light .lg.pg{color:#336791}.light .lg.mg{color:#2f8a43}
.env{font-size:11.5px;color:var(--dim)}.env.p{color:var(--red)}.env.s{color:var(--amb)}
.w .ni.fo{color:var(--mut);gap:6px;padding-left:6px}.w .ni.co{padding-left:26px}.w .ni.co .env{margin-left:auto}.w .ni.obj{padding-left:49px!important}
.tri{justify-self:start;display:inline-flex;border:1px solid var(--line2);border-radius:7px;padding:2px;gap:1px}.w .tri button{height:22px;width:50px;text-align:center;border-radius:5px;color:var(--dim);font-size:12px}
.w .tri .a{background:var(--grnbg);color:var(--grn)}.w .tri .k{background:var(--ambbg);color:var(--amb)}.w .tri .x{background:var(--redbg);color:var(--red)}
.badge{min-width:18px;height:18px;border-radius:9px;background:var(--acc);color:var(--bg);font-size:11px;font-weight:600;display:inline-flex;align-items:center;justify-content:center;padding:0 5px;margin-left:auto}
.main{flex:1;min-width:0;display:flex;flex-direction:column}
.tabs{height:44px;display:flex;align-items:center;gap:2px;padding:0 12px;border-bottom:1px solid var(--line);flex:none}
.w .tab{height:28px;padding:0 10px;border-radius:6px;display:flex;align-items:center;gap:7px;color:var(--mut)}.w .tab.on{background:var(--sel);color:var(--fg)}
.bar{height:44px;display:flex;align-items:center;gap:8px;padding:0 16px;flex:none}
.w .btn{height:28px;padding:0 10px;border-radius:6px;border:1px solid var(--line2);display:inline-flex;align-items:center;gap:7px;white-space:nowrap;font-weight:500}
.w .btn.pri{background:var(--btn);color:var(--btnfg);border-color:var(--btn)}.w .btn.gh{border-color:transparent;color:var(--mut);font-weight:400}
.w .btn.dgr{color:var(--red)}
kbd{font:500 11px/16px Inter,system-ui,sans-serif;color:var(--dim);letter-spacing:.02em}.pri kbd{color:inherit;opacity:.65}
.pill{height:22px;padding:0 8px;border-radius:5px;display:inline-flex;align-items:center;gap:6px;font-size:12px;background:var(--raise);color:var(--mut);white-space:nowrap}
.pill.p{background:var(--redbg);color:var(--red)}.pill.a{background:var(--ambbg);color:var(--amb)}.pill.o{background:var(--grnbg);color:var(--grn)}.pill.i{background:var(--accbg);color:var(--acc)}
.w .seg{display:inline-flex;border:1px solid var(--line2);border-radius:7px;padding:2px;gap:1px}.w .seg button{height:22px;padding:0 10px;border-radius:5px;color:var(--mut);font-size:12px}.w .seg .on{background:var(--sel);color:var(--fg)}
.code{padding:8px 0;font-family:'JetBrains Mono',ui-monospace,monospace;font-size:13px;line-height:22px;font-feature-settings:'calt' 0}
.ln{display:flex;white-space:pre;height:22px}.ln>u{width:52px;padding-right:18px;text-align:right;color:var(--dim);opacity:.75;text-decoration:none;flex:none}.ln.cur{background:var(--hover)}.ln.cur>u{color:var(--fg);opacity:1}
.K{color:var(--k)}.S{color:var(--s)}.N{color:var(--n)}.F{color:var(--f)}.C{color:var(--dim)}
.car{display:inline-block;width:2px;height:16px;background:var(--acc);vertical-align:-3px}
.pop{position:absolute;background:var(--pop);border:1px solid var(--line2);border-radius:9px;box-shadow:0 12px 32px rgba(0,0,0,.38),0 2px 6px rgba(0,0,0,.24);overflow:hidden}
.light .pop{box-shadow:0 14px 36px rgba(20,20,30,.16),0 2px 6px rgba(20,20,30,.08)}
.ac{display:flex;align-items:center;gap:10px;height:28px;padding:0 10px;border-radius:5px;font-family:'JetBrains Mono',monospace;font-size:12.5px}.ac.on{background:var(--sel)}.ac b{color:var(--acc);font-weight:500}.ac span:last-child{margin-left:auto;color:var(--dim);font-size:11.5px}
.gr{display:grid;font-family:'JetBrains Mono',monospace;font-size:12.5px;line-height:29px;font-feature-settings:'calt' 0}
.gr>div{height:30px;padding:0 12px;border-bottom:1px solid var(--line);border-right:1px solid var(--line);white-space:nowrap;overflow:hidden;text-overflow:ellipsis}
.gr>.h{font:500 12.5px/29px Inter,system-ui,sans-serif;background:var(--bg);color:var(--fg)}.gr>.h em{font:400 11.5px 'JetBrains Mono',monospace;color:var(--dim);margin-left:7px}
.gr>.x{color:var(--dim);text-align:right;font-size:11.5px}.gr>.R{text-align:right}.gr>.sel{background:var(--accbg)}.gr>.ed{background:var(--ambbg);color:var(--amb)}.gr>.nw{background:var(--grnbg)}.gr>.nul{color:var(--dim);font-style:italic}
.foot{height:36px;border-top:1px solid var(--line);display:flex;align-items:center;gap:14px;padding:0 16px;color:var(--mut);font-size:12px;flex:none}
.hr{height:1px;background:var(--line);flex:none}
.insp{width:320px;flex:none;border-left:1px solid var(--line);display:flex;flex-direction:column}
.kv{display:grid;grid-template-columns:112px 1fr;gap:9px 12px;padding:4px 16px 16px}.kv>span:nth-child(odd){color:var(--dim)}
.w h1,.w h2{margin:0;font-weight:600;letter-spacing:-.012em}.w h1{font-size:18px;line-height:26px}.w h2{font-size:13.5px;line-height:20px}
.box{border:1px solid var(--line);border-radius:9px;overflow:hidden}
.w .inp{height:32px;border:1px solid var(--line2);border-radius:7px;padding:0 10px;display:flex;align-items:center;gap:8px;width:100%}
.w .chip{height:24px;padding:0 8px;border-radius:5px;background:var(--raise);border:1px solid var(--line2);display:inline-flex;align-items:center;gap:5px;font-size:12.5px;white-space:nowrap}
.w .chip svg:not(.lg){width:12px;height:12px;color:var(--dim)}
.sw{width:28px;height:16px;border-radius:8px;background:var(--line2);position:relative;flex:none}.sw::after{content:'';position:absolute;left:2px;top:2px;width:12px;height:12px;border-radius:6px;background:var(--mut)}.sw.on{background:var(--acc)}.sw.on::after{left:14px;background:var(--bg)}
.pb{height:4px;border-radius:2px;background:var(--line2);width:72px;overflow:hidden}.pb i{display:block;height:4px;background:var(--mut)}
"""

P = dict(
 search='M7 12A5 5 0 1 0 7 2a5 5 0 0 0 0 10ZM11 11l3 3', inbox='M2 9h3.5l1 2h3l1-2H14M2 9l2-6h8l2 6v4H2Z', clock='M8 14A6 6 0 1 0 8 2a6 6 0 0 0 0 12ZM8 5v3l2 1.5',
 mark='M4 2h8v12l-4-3-4 3Z', table='M2 3h12v10H2ZM2 6.5h12M6.5 6.5V13', braces='M6 2.5c-2 0-2 1-2 2.500S3.500 8 2.500 8C3.500 8 4 9.500 4 11s0 2.500 2 2.500M10 2.500c2 0 2 1 2 2.500s.5 3 1.500 3c-1 0-1.500 1.500-1.500 3s0 2.500-2 2.500',
 cyl='M3 4c0-1 2.200-2 5-2s5 1 5 2-2.200 2-5 2-5-1-5-2ZM3 4v8c0 1 2.200 2 5 2s5-1 5-2V4M3 8c0 1 2.200 2 5 2s5-1 5-2',
 plus='M8 3v10M3 8h10', play='M5 3l8 5-8 5Z', down='M4 6l4 4 4-4', right='M6 4l4 4-4 4', key='M10 9a3.500 3.500 0 1 0-3.300-2.300L2 11.400V14h2.600v-1.600h1.600v-1.600L7.700 9.300C8.400 9.100 9.200 9 10 9ZM10.500 5.500h0',
 link='M7 9a2.500 2.500 0 0 0 3.600.3l2-2A2.500 2.500 0 0 0 9 3.800l-1 1M9 7a2.500 2.500 0 0 0-3.600-.3l-2 2A2.500 2.500 0 0 0 7 12.200l1-1',
 shield='M8 2l5 2v4c0 3-2.200 5-5 6-2.800-1-5-3-5-6V4Z', filter='M2 4h12M4.500 8h7M6.500 12h3', cols='M2 3h12v10H2ZM10 3v10', gear='M8 10a2 2 0 1 0 0-4 2 2 0 0 0 0 4ZM8 2v2M8 12v2M2 8h2M12 8h2M3.800 3.800l1.400 1.400M10.800 10.800l1.400 1.400M12.200 3.800l-1.400 1.400M5.200 10.800l-1.400 1.400',
 fold='M2 4.500h4l1.500 1.500H14v6.500H2Z', bell='M4 11V7a4 4 0 0 1 8 0v4l1 1.500H3ZM7 14h2', bot='M3 6h10v7H3ZM8 6V3M6 9v1M10 9v1', lock='M4 7h8v7H4ZM5.500 7V5a2.500 2.500 0 0 1 5 0v2', x='M4 4l8 8M12 4l-8 8', check='M3 8.500l3.200 3L13 4.500', out='M6 4h6v6M12 4l-8 8', grip='M6 4h0M10 4h0M6 8h0M10 8h0M6 12h0M10 12h0', term='M2 3h12v10H2ZM5 6.500L7 8l-2 1.500M8.500 10H11', eye='M1.500 8S4 3.500 8 3.500 14.500 8 14.500 8 12 12.500 8 12.500 1.500 8 1.500 8ZM8 9.500a1.500 1.500 0 1 0 0-3 1.500 1.500 0 0 0 0 3Z', more='M3.500 8h0M8 8h0M12.500 8h0')
LOGO=dict(pg=('M23.5594 14.7228a.5269.5269 0 0 0-.0563-.1191c-.139-.2632-.4768-.3418-1.0074-.2321-1.6533.3411-2.2935.1312-2.5256-.0191 1.342-2.0482 2.445-4.522 3.0411-6.8297.2714-1.0507.7982-3.5237.1222-4.7316a1.5641 1.5641 0 0 0-.1509-.235C21.6931.9086 19.8007.0248 17.5099.0005c-1.4947-.0158-2.7705.3461-3.1161.4794a9.449 9.449 0 0 0-.5159-.0816 8.044 8.044 0 0 0-1.3114-.1278c-1.1822-.0184-2.2038.2642-3.0498.8406-.8573-.3211-4.7888-1.645-7.2219.0788C.9359 2.1526.3086 3.8733.4302 6.3043c.0409.818.5069 3.334 1.2423 5.7436.4598 1.5065.9387 2.7019 1.4334 3.582.553.9942 1.1259 1.5933 1.7143 1.7895.4474.1491 1.1327.1441 1.8581-.7279.8012-.9635 1.5903-1.8258 1.9446-2.2069.4351.2355.9064.3625 1.39.3772a.0569.0569 0 0 0 .0004.0041 11.0312 11.0312 0 0 0-.2472.3054c-.3389.4302-.4094.5197-1.5002.7443-.3102.064-1.1344.2339-1.1464.8115-.0025.1224.0329.2309.0919.3268.2269.4231.9216.6097 1.015.6331 1.3345.3335 2.5044.092 3.3714-.6787-.017 2.231.0775 4.4174.3454 5.0874.2212.5529.7618 1.9045 2.4692 1.9043.2505 0 .5263-.0291.8296-.0941 1.7819-.3821 2.5557-1.1696 2.855-2.9059.1503-.8707.4016-2.8753.5388-4.1012.0169-.0703.0357-.1207.057-.1362.0007-.0005.0697-.0471.4272.0307a.3673.3673 0 0 0 .0443.0068l.2539.0223.0149.001c.8468.0384 1.9114-.1426 2.5312-.4308.6438-.2988 1.8057-1.0323 1.5951-1.6698zM2.371 11.8765c-.7435-2.4358-1.1779-4.8851-1.2123-5.5719-.1086-2.1714.4171-3.6829 1.5623-4.4927 1.8367-1.2986 4.8398-.5408 6.108-.13-.0032.0032-.0066.0061-.0098.0094-2.0238 2.044-1.9758 5.536-1.9708 5.7495-.0002.0823.0066.1989.0162.3593.0348.5873.0996 1.6804-.0735 2.9184-.1609 1.1504.1937 2.2764.9728 3.0892.0806.0841.1648.1631.2518.2374-.3468.3714-1.1004 1.1926-1.9025 2.1576-.5677.6825-.9597.5517-1.0886.5087-.3919-.1307-.813-.5871-1.2381-1.3223-.4796-.839-.9635-2.0317-1.4155-3.5126zm6.0072 5.0871c-.1711-.0428-.3271-.1132-.4322-.1772.0889-.0394.2374-.0902.4833-.1409 1.2833-.2641 1.4815-.4506 1.9143-1.0002.0992-.126.2116-.2687.3673-.4426a.3549.3549 0 0 0 .0737-.1298c.1708-.1513.2724-.1099.4369-.0417.156.0646.3078.26.3695.4752.0291.1016.0619.2945-.0452.4444-.9043 1.2658-2.2216 1.2494-3.1676 1.0128zm2.094-3.988-.0525.141c-.133.3566-.2567.6881-.3334 1.003-.6674-.0021-1.3168-.2872-1.8105-.8024-.6279-.6551-.9131-1.5664-.7825-2.5004.1828-1.3079.1153-2.4468.079-3.0586-.005-.0857-.0095-.1607-.0122-.2199.2957-.2621 1.6659-.9962 2.6429-.7724.4459.1022.7176.4057.8305.928.5846 2.7038.0774 3.8307-.3302 4.7363-.084.1866-.1633.3629-.2311.5454zm7.3637 4.5725c-.0169.1768-.0358.376-.0618.5959l-.146.4383a.3547.3547 0 0 0-.0182.1077c-.0059.4747-.054.6489-.115.8693-.0634.2292-.1353.4891-.1794 1.0575-.11 1.4143-.8782 2.2267-2.4172 2.5565-1.5155.3251-1.7843-.4968-2.0212-1.2217a6.5824 6.5824 0 0 0-.0769-.2266c-.2154-.5858-.1911-1.4119-.1574-2.5551.0165-.5612-.0249-1.9013-.3302-2.6462.0044-.2932.0106-.5909.019-.8918a.3529.3529 0 0 0-.0153-.1126 1.4927 1.4927 0 0 0-.0439-.208c-.1226-.4283-.4213-.7866-.7797-.9351-.1424-.059-.4038-.1672-.7178-.0869.067-.276.1831-.5875.309-.9249l.0529-.142c.0595-.16.134-.3257.213-.5012.4265-.9476 1.0106-2.2453.3766-5.1772-.2374-1.0981-1.0304-1.6343-2.2324-1.5098-.7207.0746-1.3799.3654-1.7088.5321a5.6716 5.6716 0 0 0-.1958.1041c.0918-1.1064.4386-3.1741 1.7357-4.4823a4.0306 4.0306 0 0 1 .3033-.276.3532.3532 0 0 0 .1447-.0644c.7524-.5706 1.6945-.8506 2.802-.8325.4091.0067.8017.0339 1.1742.081 1.939.3544 3.2439 1.4468 4.0359 2.3827.8143.9623 1.2552 1.9315 1.4312 2.4543-1.3232-.1346-2.2234.1268-2.6797.779-.9926 1.4189.543 4.1729 1.2811 5.4964.1353.2426.2522.4522.2889.5413.2403.5825.5515.9713.7787 1.2552.0696.087.1372.1714.1885.245-.4008.1155-1.1208.3825-1.0552 1.717-.0123.1563-.0423.4469-.0834.8148-.0461.2077-.0702.4603-.0994.7662zm.8905-1.6211c-.0405-.8316.2691-.9185.5967-1.0105a2.8566 2.8566 0 0 0 .135-.0406 1.202 1.202 0 0 0 .1342.103c.5703.3765 1.5823.4213 3.0068.1344-.2016.1769-.5189.3994-.9533.6011-.4098.1903-1.0957.333-1.7473.3636-.7197.0336-1.0859-.0807-1.1721-.151zm.5695-9.2712c-.0059.3508-.0542.6692-.1054 1.0017-.055.3576-.112.7274-.1264 1.1762-.0142.4368.0404.8909.0932 1.3301.1066.887.216 1.8003-.2075 2.7014a3.5272 3.5272 0 0 1-.1876-.3856c-.0527-.1276-.1669-.3326-.3251-.6162-.6156-1.1041-2.0574-3.6896-1.3193-4.7446.3795-.5427 1.3408-.5661 2.1781-.463zm.2284 7.0137a12.3762 12.3762 0 0 0-.0853-.1074l-.0355-.0444c.7262-1.1995.5842-2.3862.4578-3.4385-.0519-.4318-.1009-.8396-.0885-1.2226.0129-.4061.0666-.7543.1185-1.0911.0639-.415.1288-.8443.1109-1.3505.0134-.0531.0188-.1158.0118-.1902-.0457-.4855-.5999-1.938-1.7294-3.253-.6076-.7073-1.4896-1.4972-2.6889-2.0395.5251-.1066 1.2328-.2035 2.0244-.1859 2.0515.0456 3.6746.8135 4.8242 2.2824a.908.908 0 0 1 .0667.1002c.7231 1.3556-.2762 6.2751-2.9867 10.5405zm-8.8166-6.1162c-.025.1794-.3089.4225-.6211.4225a.5821.5821 0 0 1-.0809-.0056c-.1873-.026-.3765-.144-.5059-.3156-.0458-.0605-.1203-.178-.1055-.2844.0055-.0401.0261-.0985.0925-.1488.1182-.0894.3518-.1226.6096-.0867.3163.0441.6426.1938.6113.4186zm7.9305-.4114c.0111.0792-.049.201-.1531.3102-.0683.0717-.212.1961-.4079.2232a.5456.5456 0 0 1-.075.0052c-.2935 0-.5414-.2344-.5607-.3717-.024-.1765.2641-.3106.5611-.352.297-.0414.6111.0088.6356.1851z','#6b9bd1','#336791','PostgreSQL'),mg=('M17.193 9.555c-1.264-5.58-4.252-7.414-4.573-8.115-.28-.394-.53-.954-.735-1.44-.036.495-.055.685-.523 1.184-.723.566-4.438 3.682-4.74 10.02-.282 5.912 4.27 9.435 4.888 9.884l.07.05A73.49 73.49 0 0111.91 24h.481c.114-1.032.284-2.056.51-3.07.417-.296.604-.463.85-.693a11.342 11.342 0 003.639-8.464c.01-.814-.103-1.662-.197-2.218zm-5.336 8.195s0-8.291.275-8.29c.213 0 .49 10.695.49 10.695-.381-.045-.765-1.76-.765-2.405z','#4fb761','#2f8a43','MongoDB'))
def logo(k,z=15): return f'<svg class="lg {k}" viewBox="0 0 24 24" role="img" aria-label="{LOGO[k][3]}" style="width:{z}px;height:{z}px"><path d="{LOGO[k][0]}"></path></svg>'
CONN={'shop-prod':('pg','p'),'shop-staging':('pg','s'),'shop-dev':('pg','d'),'activity-prod':('mg','p'),'activity-dev':('mg','d'),'blog':('pg','d'),'notes':('mg','d'),'shop-reporting':('pg','p')}
ENV=dict(p='prod',s='staging',d='dev')
def env(e): return f'<span class="env {e}">{ENV[e]}</span>'
def cn(n,z=15): k,e=CONN[n]; return f'{logo(k,z)}<span>{n}</span>{env(e)}'
def ic(n, st=''): return f'<svg viewBox="0 0 16 16" aria-hidden="true" style="{st}"><path d="{P[n]}"></path></svg>'

KW='select|from|join|on|where|and|or|group by|order by|desc|asc|as|interval|limit|update|set|not|null|in|is|insert|into|values|delete|references|between'
def hl(t, lang):
    e=html.escape(t, quote=False)
    if lang=='sql': rx=re.compile(r"(--.*$)|('[^']*')|\b("+KW+r")\b|\b(\d[\d_.]*)\b|\b(\w+)(?=\()", re.I)
    else: rx=re.compile(r"(//.*$)|(\"[^\"]*\"?)|\b(const|let|for|of|if|return|new|true|false|null)\b|\b(\d[\d_.]*)\b|\b(\w+)(?=\()")
    return rx.sub(lambda m: next(f'<span class="{c}">{g}</span>' for c,g in zip('CSKNF',m.groups()) if g), e)
def code(src, lang='sql', cur=None, caret='|', start=1):
    o=[]
    for i,l in enumerate(src.strip('\n').split('\n'), start):
        a,_,b=l.partition('¦'); body=hl(a,lang)+('<span class="car"></span>'+hl(b,lang) if '¦' in l else '')
        o.append(f'<div class="ln{" cur" if i==cur else ""}"><u>{i}</u><span>{body}</span></div>')
    return '<div class="code">'+''.join(o)+'</div>'

PG=[('orders','1.2M'),('customers','84k'),('line_items','4.8M'),('products','2.1k'),('refunds','9.4k'),('shipments','1.1M'),('stores','36')]
MG=[('carts','2.1M'),('events','310M'),('sessions','18M'),('users','84k')]
FOLD=[('Shop',1,['shop-prod','shop-staging','shop-dev']),('Activity',1,['activity-prod','activity-dev']),('Personal',0,['blog','notes'])]
def side(on='', conn='shop-prod', obj=None, appr=3, agent=('Claude Code','reading shop-dev')):
    def ni(k,i,t,x=''): return f'<button class="ni{" on" if on==k else ""}">{ic(i)}<span>{t}</span>{x}</button>'
    sm='width:12px;height:12px;color:var(--dim)'
    s='<div class="side"><div class="tl"><i></i><i></i><i></i></div><div class="nav">'
    s+=ni('k','search','Search or jump to','<kbd class="ct">⌘K</kbd>')+ni('appr','inbox','Approvals',f'<span class="badge">{appr}</span>' if appr else '')+ni('hist','clock','History')+ni('saved','mark','Saved queries')
    s+='</div><div class="sec"><span>Connections</span><span class="r" style="gap:10px"><button aria-label="New folder">'+ic('fold','width:14px;height:14px')+'</button><button aria-label="Add connection">'+ic('plus','width:14px;height:14px')+'</button></span></div><div class="nav">'
    for name,opn,cs in FOLD:
        s+=f'<button class="ni fo">{ic("down" if opn else "right",sm)}<span>{name}</span>'+('' if opn else f'<span class="ct num">{len(cs)}</span>')+'</button>'
        for n in cs if opn else []:
            k,e=CONN[n]; op=n==conn
            s+=f'<button class="ni co"{" style=\"color:var(--fg)\"" if op else ""}>{logo(k)}<span>{n}</span>{env(e)}</button>'
            if op:
                for o,ct in (PG if k=='pg' else MG): s+=f'<button class="ni obj{" on" if obj==o else ""}"><span>{o}</span><span class="ct num">{ct}</span></button>'
    s+='</div><div class="g"></div><div class="hr"></div><div class="nav" style="padding:8px">'
    s+=f'<button class="ni{" on" if on=="agents" else ""}" style="height:40px">{ic("bot")}<span class="c" style="line-height:16px"><span style="color:var(--fg)">{agent[0]}</span><span class="dim" style="font-size:11.5px">{agent[1]}</span></span></button>'+ni('set','gear','Settings','<kbd class="ct">⌘,</kbd>')
    return s+'</div></div>'
def tabs(ts):
    s='<div class="tabs">'
    for k,t,e,on in ts: s+=f'<button class="tab{" on" if on else ""}">{logo(k,14) if k in LOGO else ic(k)}<span>{t}</span>{env(e) if e else ""}</button>'
    return s+f'<button class="tab" aria-label="New query">{ic("plus")}</button><span class="g"></span><button class="btn gh" aria-label="Toggle details panel">{ic("cols")}</button></div>'
def btn(t,cls='',i=None,k=None): return f'<button class="btn {cls}">{ic(i) if i else ""}<span>{t}</span>{f"<kbd>{k}</kbd>" if k else ""}</button>'
def seg(*o, on=0): return '<div class="seg">'+''.join(f'<button class="{"on" if i==on else ""}">{t}</button>' for i,t in enumerate(o))+'</div>'
def chip(t): return f'<button class="chip">{t}{ic("down")}</button>'
def grid(cols, rows, tmpl, cls=None, start=1):
    cls=cls or {}
    s=f'<div class="gr" style="grid-template-columns:44px {tmpl}"><div class="h x"></div>'
    for n,t,r in cols: s+=f'<div class="h{" R" if r else ""}">{n}<em>{t}</em></div>'
    for i,row in enumerate(rows):
        s+=f'<div class="x">{i+start}</div>'
        for j,v in enumerate(row):
            c=cls.get((i,j),'')+(' R' if cols[j][2] else '')+(' nul' if v=='null' else '')
            s+=f'<div class="{c.strip()}">{v}</div>'
    return s+'</div>'
def win(inner, theme='', over=''): return f'<div class="w {theme}">{inner}{over}</div>'
