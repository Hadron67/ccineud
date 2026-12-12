# Agents指令

* 当用户说「按照设计」时，如与代码或文档有冲突应该以用户的说法为准。
* 无指令时不要读取`doc/archived/`中的已归档文件
* 以下crate目前还是代码框架，修改和审查时应按照代码框架的要求：
    * `modules/client`
    * `modules/ui`
    * `modules/ui-macros`

## 编码规范
* 代码之间要做到**最小耦合**
* 不要定义多余的类型、字段、函数
* 添加accessor的时候要慎重，因为容易破坏封装原则
* 尽量避免使用下列struct或函数或特性，如确需使用需要向用户确认。
    * 智能指针`Rc`和`Arc`
    * `Cell`，`RefCell`，`UnsafeCell`
    * `unsafe`代码
* 使用`use`时不要使用通配符
