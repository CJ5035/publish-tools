'use strict'
const parser = require('./babel-parser.cjs')
const assert = require('node:assert/strict')
const literal = value => JSON.stringify(value).replace(/\u2028/g, '\\u2028').replace(/\u2029/g, '\\u2029')
function check(ok) { if (!ok) throw Error('PdaScriptAmbiguous') }
function one(items) { check(items.length === 1); return items[0] }
function find(root, type, test = () => true) {
  const result = []
  function walk(node) {
    if (!node || typeof node !== 'object') return
    if (node.type === type && test(node)) result.push(node)
    for (const key of Object.keys(node)) {
      const value = node[key]
      if (Array.isArray(value)) value.forEach(walk)
      else if (value?.type) walk(value)
    }
  }
  walk(root)
  return result
}
function path(node) {
  if (node?.type === 'Identifier') return node.name
  if (node?.type === 'MemberExpression' && !node.computed) return path(node.object) + '.' + node.property.name
  return ''
}
function prop(obj, name) {
  check(obj.type === 'ObjectExpression')
  return one(obj.properties.filter(p => {
    check(!p.computed && p.type === 'ObjectProperty')
    return (p.key.name ?? p.key.value) === name
  })).value
}
function locate(source, kind, requirePrivate = false) {
  const ast = parser.parse(source, { sourceType: 'unambiguous' }).program
  if (kind === 'login') {
    const fn = one(find(ast, 'ExportDefaultDeclaration')).declaration
    check(fn.type === 'FunctionDeclaration')
    const branch = one(find(fn, 'IfStatement', n => path(n.test) === 'window.cordova')).alternate
    check(branch?.type === 'BlockStatement')
    const call = one(find(branch, 'CallExpression', n => path(n.callee) === 'Vue.prototype.$axiosApi.login'))
    check(call.arguments.length === 2)
    return call.arguments
  }
  check(kind === 'proxy')
  const declaration = one(find(ast, 'VariableDeclarator', n => path(n.id) === 'devWebpackConfig'))
  const config = declaration.init
  check(path(config.callee) === 'merge' && config.arguments.length === 2 && path(config.arguments[0]) === 'baseWebpackConfig')
  const exp = one(find(ast, 'AssignmentExpression', n => path(n.left) === 'module.exports')).right
  check(exp.type === 'NewExpression' && path(exp.callee) === 'Promise' && path(exp.arguments[0].params[0]) === 'resolve')
  const done = one(find(exp, 'CallExpression', n => path(n.callee) === 'resolve'))
  check(done.arguments.length === 1 && path(done.arguments[0]) === 'devWebpackConfig')
  for (const a of find(ast, 'AssignmentExpression')) {
    if (source.slice(a.left.start, a.left.end).startsWith('devWebpackConfig')) {
      check(path(a.left) === 'devWebpackConfig.devServer.port' && path(a.right) === 'port')
    }
  }
  // Reject aliases and additional writes even when hidden behind calls or computed keys.
  const allowed = new Set([declaration.id, done.arguments[0]])
  for (const a of find(exp,'AssignmentExpression', n => path(n.left) === 'devWebpackConfig.devServer.port')) {
    check(a.operator === '=' && path(a.right) === 'port')
    allowed.add(a.left.object.object)
  }
  for (const call of find(exp,'CallExpression', n => path(n.callee) === 'devWebpackConfig.plugins.push')) {
    allowed.add(call.callee.object.object)
  }
  check(find(ast,'Identifier', n => n.name === 'devWebpackConfig').every(n => allowed.has(n)))
  const server = prop(config.arguments[1], 'devServer')
  check(server.properties.every(p => !['before','after','setup','features','disableHostCheck','https','writeToDisk'].includes(p.key?.name ?? p.key?.value)))
  check(prop(server,'proxy').properties.length === 1)
  for (const key of ['host','port']) {
    const value = prop(server, key)
    check(value.operator === '||' && path(value.left) === 'process.env.' + key.toUpperCase())
  }
  check(path(prop(server,'open')) === 'config.dev.autoOpenBrowser')
  const route = prop(prop(server,'proxy'),'/api/*')
  check(route.properties.filter(p => p.key?.name === 'changeOrigin').every(p => p.value.value === true))
  check(route.properties.every(p => ['changeOrigin','target'].includes(p.key?.name)))
  const headers = server.properties.filter(p => (p.key.name ?? p.key.value) === 'headers')
  if (requirePrivate) {
    check(prop(one(headers).value, 'Cache-Control').value === 'no-store')
  } else check(headers.length === 0)
  const target = prop(route, 'target')
  return Object.assign([target], { insert: server.start + 1 })
}
function processFile(source, kind, values) {
  const nodes = locate(source, kind)
  check(nodes.every(n => n.type === 'StringLiteral'))
  if (!values) return nodes.map(({start,end}) => ({start,end}))
  check(values.length === nodes.length && values.every(v => typeof v === 'string'))
  let right = source.length
  for (let i = nodes.length - 1; i >= 0; i--) {
    const n = nodes[i]
    check(n.end <= right && n.start < n.end)
    if (n.value !== values[i]) source = source.slice(0,n.start) + literal(values[i]) + source.slice(n.end)
    right = n.start
  }
  // Private Chromium profiles can still cache the development bundle on disk.
  if (kind === 'proxy') {
    source = source.slice(0,nodes.insert) + "headers:{'Cache-Control':'no-store'}," + source.slice(nodes.insert)
  }
  assert.deepEqual(locate(source,kind,true).map(n => n.value), values)
  return source
}
function checkExport(ast, exp) {
  const keys = new Set(find(ast, 'ObjectProperty', n => !n.computed && !n.shorthand).map(n => n.key))
  check(find(ast,'Identifier', n => n.name === 'module').every(n => n === exp.left.object || keys.has(n)))
  check(!find(ast,'Identifier', n => n.name === 'exports' && n !== exp.left.property).length)
}
function inspectBase(source) {
  const base = parser.parse(source)
  const config = one(find(base, 'VariableDeclarator', n => path(n.id) === 'webpackConfig'))
  const exp = one(find(base, 'AssignmentExpression', n => path(n.left) === 'module.exports'))
  check(exp.operator === '=' && path(exp.right.callee) === 'vuxLoader.merge')
  const ref = exp.right.arguments[0]
  check(path(ref) === 'webpackConfig')
  check(find(base,'Identifier', n => n.name === 'webpackConfig').every(n => n === config.id || n === ref))
  checkExport(base, exp)
  check(!find(base, 'ObjectProperty', n => (n.key.name ?? n.key.value) === 'devServer').length)
  const alias = prop(prop(prop(config.init, 'resolve'), 'alias'), '@')
  check(path(alias.callee) === 'resolve' && one(alias.arguments).value === 'src')
}
function inspect(input) {
  const {login,proxy,script,entries,settings,values} = input
  check(script === 'webpack-dev-server --inline --progress --config build/webpack.dev.conf.js')
  inspectBase(input.base)
  const module = parser.parse(proxy)
  const declaration = one(find(module, 'VariableDeclarator', n => path(n.id) === 'baseWebpackConfig'))
  const merge = one(find(module,'CallExpression', n => path(n.callee) === 'merge'))
  check(find(module,'Identifier', n => n.name === 'baseWebpackConfig')
    .every(n => n === declaration.id || n === merge.arguments[0]))
  const exp = one(find(module,'AssignmentExpression', n => path(n.left) === 'module.exports'))
  checkExport(module, exp)
  for (const [name, dep] of [['merge','webpack-merge'], ['baseWebpackConfig','./webpack.base.conf']]) {
    const init = one(find(module, 'VariableDeclarator', n => path(n.id) === name)).init
    check(path(init.callee) === 'require' && one(init.arguments).value === dep)
  }
  const dev = prop(one(find(parser.parse(settings),'AssignmentExpression', n => path(n.left) === 'module.exports')).right,'dev')
  check(prop(dev,'autoOpenBrowser').value === false && prop(dev,'port').value === 9000)
  check(entries.length === 2)
  for (const entry of entries) {
    const js = one([...entry.matchAll(/<script\b[^>]*>([\s\S]*?)<\/script>/gi)])[1]
    const ast = parser.parse(js,{sourceType:'module'}).program
    const imp = one(find(ast,'ImportDeclaration', n => n.source.value === '@/assets/js/devLogin.js'))
    const name = one(imp.specifiers).local.name
    check(find(ast,'CallExpression', n => path(n.callee) === name).length > 0)
  }
  return {login:processFile(login,'login',values?.slice(0,2)),proxy:processFile(proxy,'proxy',values?.slice(2))}
}
function selfTest() {
  const base = "let webpackConfig={resolve:{alias:{'@':resolve('src')}}};module.exports=vuxLoader.merge(webpackConfig,{})"
  inspectBase(base)
  for (const extra of ['webpackConfig.devServer={}', 'const alias=webpackConfig;', 'module.exports.devServer={}']) {
    assert.throws(()=>inspectBase(base+';'+extra))
  }
  const call = "Vue.prototype.$axiosApi.login('a','b')"
  const prefix = '\uFEFF/* 中文😀 ' + call + ' */ export default function f(){if(window.cordova){' + call + '}else{'
  const source = prefix + call + '}}\r\n'
  const values = ["a'\"\\\n","测试\u2028\u2029"]
  assert.equal(processFile(source,'login',values), prefix+'Vue.prototype.$axiosApi.login('+values.map(literal).join(',')+')}}\r\n')
  for (const other of [call+';'+call,call.replace("'a'",'a')]) assert.throws(()=>processFile(prefix+other+'}}','login'))
  const proxy = "const devWebpackConfig=merge(baseWebpackConfig,{devServer:{host:process.env.HOST||'x',port:process.env.PORT||1,open:config.dev.autoOpenBrowser,proxy:{'/api/*':{target:'x'}}}});module.exports=new Promise(resolve=>resolve(devWebpackConfig))"
  assert.equal(processFile(proxy,'proxy',['y']),proxy.replace("'x'}}",'"y"}}').replace('devServer:{',"devServer:{headers:{'Cache-Control':'no-store'},"))
  for (const other of ['...obj,', '[foo]:1,','target:"z",']) assert.throws(()=>processFile(proxy.replace('target:',other+'target:'),'proxy'))
  for (const other of ['const alias=devWebpackConfig;', 'Object.assign(devWebpackConfig.devServer,{})', 'devWebpackConfig[dynamic]=1']) {
    assert.throws(()=>processFile(proxy+';'+other,'proxy'))
  }
  assert.throws(()=>processFile(proxy.replace('proxy:{',"proxy:{'/api':{},"),'proxy'))
  assert.throws(()=>inspect({script:'webpack --config wrong.js'}))
  console.log('pda self-test OK')
}
if (process.argv[2] === '--self-test') selfTest()
else if (process.argv[2] === 'launch') {
  let grant = ''
  process.stdin.setEncoding('utf8').on('data', part => { grant += part }).once('end', () => {
    if (grant !== 'GO\n') { process.exitCode = 2; return }
    const [, , , npm, cwd] = process.argv
    const env = {...process.env, NODE_OPTIONS:'--openssl-legacy-provider', npm_config_logs_max:'0', npm_config_update_notifier:'false'}
    delete env.NODE_PATH
    const child = require('node:child_process').spawn(process.execPath,[npm,'run','dev','--','--stdin'],{cwd,env,stdio:['pipe','ignore','ignore'],shell:false})
    // Keep grant and shutdown separate. Never send compilation output to the supervisor.
    const pulse = setInterval(() => {
      if (!process.stdout.writableNeedDrain) process.stdout.write('.')
    }, 500)
    pulse.unref()
    process.stdout.once('error', () => { clearInterval(pulse); child.stdin.end() })
    child.stdin.on('error', () => {})
    child.once('error',()=>{process.exitCode=3})
    child.once('exit',code=>{process.exitCode=code??3})
  })
} else {
  try {
    const input = JSON.parse(require('node:fs').readFileSync(0,'utf8'))
    check(process.argv[2] === (input.values ? 'patch' : 'inspect'))
    process.stdout.write(JSON.stringify(inspect(input)))
  } catch { process.exitCode = 2 }
}
