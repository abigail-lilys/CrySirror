local Base=createTJSClass("BridgeNode");
class Child extends Base {
    links=null;
    constructor(n) { base.constructor(n); this.links=[this]; }
    function extra(n) { return this.readValue()+n; }
}
node <- Child(40);
return node;
