#!/usr/bin/env python3
"""Exercise real stdio MCP in a fresh temporary store; never touch personal data."""
import json, os, subprocess, sys, tempfile

binary = os.environ.get('JIANDU_BIN', 'jiandu')
zh = sys.argv[1:] == ['zh']
root = tempfile.mkdtemp(prefix='jiandu-field-notes-')
proc = subprocess.Popen([binary, '--data-dir', root], stdin=subprocess.PIPE,
                        stdout=subprocess.PIPE, text=True)
serial = 0

def request(method, params):
    global serial
    serial += 1
    proc.stdin.write(json.dumps(dict(jsonrpc='2.0', id=serial, method=method, params=params))+'\n')
    proc.stdin.flush()
    while True:
        result = json.loads(proc.stdout.readline())
        if result.get('id') == serial:
            if 'error' in result:
                raise RuntimeError(result['error'])
            return result['result']

context = {'io.github.bigduu.jiandu/context': {'project_id': 'field-notes'}}
def memory(**args):
    response = request('tools/call', dict(name='memory', arguments=args, _meta=context))
    if response.get('isError'):
        raise RuntimeError(response)
    value = response.get('structuredContent')
    if value is None:
        value = json.loads(response['content'][0]['text'])
    print(json.dumps(dict(request=args, result=value), ensure_ascii=False))
    return value

try:
    request('initialize', dict(protocolVersion='2025-03-26', capabilities={},
                              clientInfo=dict(name='field-notes', version='1.0')))
    proc.stdin.write('{"jsonrpc":"2.0","method":"notifications/initialized"}\n')
    proc.stdin.flush()
    records = [
        ('Release window', 'Production releases go out on Fridays only. Run the test suite and review the changelog first.',
         '发布窗口', '只在周五发布正式版。发布前先运行测试，再检查更新日志。'),
        ('Theme colors', 'Use dark green on ivory for all printed guides.',
         '主题颜色', '印刷版指南统一使用象牙白底色和深绿色文字。'),
        ('Image sizes', 'Export the cover at 1600 × 900 and thumbnails at 400 × 225.',
         '图片尺寸', '封面导出为 1600 × 900，缩略图为 400 × 225。'),
        ('Preview site', 'Use npm run dev to start the local preview server.',
         '预览网站', '运行 npm run dev 启动本地预览服务。'),
    ]
    for i, record in enumerate(records):
        title, content = record[2:] if zh else record[:2]
        saved = memory(action='write', scope='project', type='reference',
                       title=title, content=content, tags=['demo'])
        if i == 0:
            target = saved['memory']['id']
    hits = memory(action='query', scope='project', query='发布' if zh else 'release')
    assert hits['data']['items'][0]['id'] == target
    item = memory(action='get', id=target)
    assert ('周五' if zh else 'Fridays') in json.dumps(item, ensure_ascii=False)
    print(json.dumps({'demo_data_dir': root}))
finally:
    proc.terminate()
    proc.wait(timeout=5)
